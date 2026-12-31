use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering::Relaxed},
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::{
    Foundation::TimeSpan,
    Media::{
        Editing::{BackgroundAudioTrack, MediaClip, MediaComposition, VideoFramePrecision},
        MediaProperties::{
            AudioEncodingProperties, AudioEncodingQuality, MediaEncodingProfile,
            VideoEncodingQuality,
        },
        Transcoding::{MediaTranscoder, TranscodeFailureReason},
    },
    Storage::{StorageFile, Streams::DataReader},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, RuntimeType},
};
use windows_future::{AsyncActionProgressHandler, AsyncStatus, IAsyncOperation};
use windows_sys::Win32::{
    Storage::FileSystem::GetDriveTypeW, System::WindowsProgramming::DRIVE_REMOTE,
};

#[derive(Default)]
pub struct Engine {
    job: Option<Job>,
}

struct Job {
    progress: Arc<Progress>,
    worker: JoinHandle<Result<Value>>,
}

#[derive(Default)]
struct Progress {
    stop: AtomicBool,
    percent: AtomicU32,
}

impl Progress {
    fn check(&self) -> Result<()> {
        ensure!(!self.stop.load(Relaxed), "Conversion cancelled");
        Ok(())
    }

    fn wait<T: RuntimeType>(&self, operation: IAsyncOperation<T>) -> Result<T> {
        while operation.Status()? == AsyncStatus::Started {
            if self.stop.load(Relaxed) {
                let _ = operation.Cancel();
                let _ = operation.join();
                bail!("Cancelled");
            }
            thread::sleep(Duration::from_millis(15));
        }
        self.check()?;
        Ok(operation.GetResults()?)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.progress.stop.store(true, Relaxed);
            let _ = job.worker.join();
        }
    }
}

impl Engine {
    fn start(
        &mut self,
        work: impl FnOnce(&Arc<Progress>) -> Result<Value> + Send + 'static,
    ) -> Result<Value> {
        ensure!(self.job.is_none(), "Finish or cancel the current job first");
        let progress = Arc::new(Progress::default());
        let task = Arc::clone(&progress);
        let worker = thread::Builder::new()
            .name("Video converter".into())
            .spawn(move || with_media(|| work(&task)))?;
        self.job = Some(Job { progress, worker });
        Ok(json!({"done": false, "percent": 0}))
    }

    pub fn handle(&mut self, request: &Value) -> Result<Value> {
        match request["op"].as_str() {
            Some("intake") => {
                ensure!(self.job.is_none(), "Finish or cancel the active job first");
                let paths: Vec<PathBuf> = serde_json::from_value(request["paths"].clone())?;
                let queued: Vec<PathBuf> = if request["queued"].is_null() {
                    Vec::new()
                } else {
                    serde_json::from_value(request["queued"].clone())?
                };
                ensure!(
                    (1..=128).contains(&paths.len()) && queued.len() <= 128,
                    "Choose 1–128 local videos, not folders."
                );
                let mut seen: HashSet<_> = queued
                    .iter()
                    .map(|p| p.to_string_lossy().to_lowercase())
                    .collect();
                let mut additions = Vec::new();
                for path in &paths {
                    validate_video(path)
                        .with_context(|| format!("Cannot add {}", path.display()))?;
                    if seen.insert(path.to_string_lossy().to_lowercase()) {
                        additions.push(path);
                    }
                }
                ensure!(
                    queued.len() + additions.len() <= 128,
                    "The queue has room for {} more videos. Select fewer or remove some rows.",
                    128 - queued.len()
                );
                Ok(json!(additions))
            }
            Some("folder") => {
                let folder = Path::new(
                    request["path"]
                        .as_str()
                        .context("Choose an output folder")?,
                );
                local(folder)?;
                ensure!(folder.is_dir(), "Choose an existing output folder");
                Ok(json!(true))
            }
            Some("inspect") => {
                let path =
                    PathBuf::from(request["path"].as_str().context("Choose a source video")?);
                validate_video(&path)?;
                self.start(move |progress| inspect(&path, progress))
            }
            Some("convert") => {
                let plan: Plan = serde_json::from_value(request.clone())?;
                plan.validate()?;
                self.start(move |progress| plan.convert(progress))
            }
            Some("cancel") => {
                if let Some(job) = &self.job {
                    job.progress.stop.store(true, Relaxed);
                }
                Ok(Value::Null)
            }
            Some("progress") => {
                let job = self.job.as_ref().context("No conversion is running")?;
                if job.worker.is_finished() {
                    let job = self.job.take().unwrap();
                    let result = job
                        .worker
                        .join()
                        .map_err(|_| anyhow::anyhow!("The Windows encoder stopped unexpectedly"))?;
                    if result.is_err() && job.progress.stop.load(Relaxed) {
                        return Ok(json!({"done": true, "cancelled": true}));
                    }
                    result
                } else {
                    Ok(json!({"done": false, "percent": job.progress.percent.load(Relaxed)}))
                }
            }
            _ => bail!("Unknown conversion request"),
        }
    }
}

fn local(path: &Path) -> Result<()> {
    ensure!(
        crate::store::local(path),
        "Choose an ordinary local drive path"
    );
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        bail!("Choose an absolute local path");
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        bail!("Network and device paths are not supported");
    };
    let root = [u16::from(letter), 58, 92, 0];
    ensure!(
        unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_REMOTE,
        "Choose a file or folder on a local drive"
    );
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if matches!(component, Component::Normal(_)) {
            let attributes = fs::symlink_metadata(&current)?.file_attributes();
            ensure!(
                attributes & (0x400 | 0x1000 | 0x40000 | 0x400000) == 0,
                "Choose a path without links or offline placeholders"
            );
        } else {
            ensure!(
                matches!(component, Component::RootDir | Component::Prefix(_)),
                "Use a full local path without parent components"
            );
        }
    }
    let resolved = fs::canonicalize(path).context("Cannot open this local path")?;
    ensure!(
        matches!(resolved.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_) | Prefix::Disk(_))),
        "The selected location is not a local drive"
    );
    Ok(())
}

fn validate_video(path: &Path) -> Result<u64> {
    local(path)?;
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    ensure!(
        matches!(
            ext.as_str(),
            "mp4" | "m4v" | "mov" | "wmv" | "avi" | "mkv" | "webm" | "3gp" | "m2ts"
        ),
        "Choose a supported video file"
    );
    let meta = fs::metadata(path)?;
    ensure!(
        meta.is_file() && (1..=512 * 1024_u64.pow(3)).contains(&meta.len()),
        "Choose a non-empty video up to 512 GiB"
    );
    Ok(meta.len())
}

fn with_media<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.context("Check your Windows Media features")?;
    let _apartment = Apartment;
    work()
}

fn storage(path: &Path) -> Result<StorageFile> {
    StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?
        .join()
        .context("Windows could not open the selected file")
}

fn still(clip: &MediaClip, video: &Video, progress: &Progress) -> Result<String> {
    let composition = MediaComposition::new()?;
    composition.Clips()?.Append(clip)?;
    let (w, h) = video.fit(224);
    let stream = progress.wait(composition.GetThumbnailAsync(
        TimeSpan {
            Duration: video.ticks / 4,
        },
        w.max(2) as i32,
        h.max(2) as i32,
        VideoFramePrecision::NearestFrame,
    )?)?;
    let length = stream.Size()?;
    ensure!((1..=1_048_576).contains(&length), "Unexpected preview size");
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    ensure!(
        reader.LoadAsync(length as u32)?.join()? == length as u32,
        "Incomplete preview"
    );
    let mut bytes = vec![0; length as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(STANDARD.encode(bytes))
}

fn inspect(path: &Path, progress: &Progress) -> Result<Value> {
    let bytes = validate_video(path)?;
    let clip = progress.wait(MediaClip::CreateFromFileAsync(&storage(path)?)?)?;
    let source = Video::from_clip(&clip)?;
    // Preview extraction is optional; the codec and duration can still be useful.
    let frame = still(&clip, &source, progress).ok();
    progress.check()?;
    Ok(json!({
        "done":true,"cancelled":false,"frame":frame,"bytes":bytes,
        "ticks":source.ticks,"width":source.width,"height":source.height,
        "video":source.codec,"audio":source.audio,"fps":source.rate.0 as f64 / source.rate.1.max(1) as f64
    }))
}

struct Video {
    width: u32,
    height: u32,
    aspect: f64,
    rate: (u32, u32),
    ticks: i64,
    codec: String,
    audio: Option<String>,
}

impl Video {
    fn read(file: &StorageFile, progress: &Progress) -> Result<Self> {
        let clip = progress
            .wait(MediaClip::CreateFromFileAsync(file)?)
            .context("Cannot decode this video. Check Windows codecs or try an H.264 MP4")?;
        Self::from_clip(&clip)
    }

    fn from_clip(clip: &MediaClip) -> Result<Self> {
        let video = clip
            .GetVideoEncodingProperties()
            .context("Choose a video, not a soundtrack")?;
        let (width, height) = (video.Width()?, video.Height()?);
        let ticks = clip.OriginalDuration()?.Duration;
        ensure!(
            width > 0 && height > 0 && ticks > 0,
            "Missing video frames or duration"
        );
        let pixel = video.PixelAspectRatio()?;
        let aspect = match (pixel.Numerator()?, pixel.Denominator()?) {
            (0, _) | (_, 0) => 1.,
            (a, b) => f64::from(a) / f64::from(b),
        };
        let fps = video.FrameRate()?;
        let tracks = clip.EmbeddedAudioTracks()?;
        let audio = if tracks.Size()? > 0 {
            Some(
                tracks
                    .GetAt(0)?
                    .GetAudioEncodingProperties()?
                    .Subtype()?
                    .to_string_lossy(),
            )
        } else {
            None
        };
        Ok(Self {
            width,
            height,
            aspect,
            rate: (fps.Numerator()?, fps.Denominator()?),
            ticks,
            codec: video.Subtype()?.to_string_lossy(),
            audio,
        })
    }

    fn fit(&self, size: u32) -> (u32, u32) {
        let w = f64::from(self.width) * self.aspect;
        let h = f64::from(self.height);
        let long = size * 16 / 9;
        let (x, y) = if w >= h { (long, size) } else { (size, long) };
        let scale = (x.min(self.width) as f64 / w).min(y.min(self.height) as f64 / h);
        let even = |n: f64, cap: u32| ((n * scale / 2.).round() as u32 * 2).min(cap & !1);
        (even(w, self.width), even(h, self.height))
    }
}

#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Format {
    Mp4,
    Wmv,
    M4a,
    Mp3,
}

#[derive(Deserialize)]
struct Plan {
    path: PathBuf,
    folder: Option<PathBuf>,
    format: Format,
    size: u32,
    video_kbps: u32,
    audio_kbps: u32,
    sound: bool,
}

impl Plan {
    fn validate(&self) -> Result<()> {
        validate_video(&self.path)?;
        if let Some(dir) = &self.folder {
            local(dir)?;
            ensure!(dir.is_dir(), "Choose a destination folder");
        }
        ensure!(
            matches!(self.size, 360 | 720 | 1080),
            "Choose a supported frame size"
        );
        ensure!(
            (250..=20000).contains(&self.video_kbps),
            "Video bitrate must be 250–20,000 kb/s"
        );
        ensure!(
            matches!(self.audio_kbps, 96 | 128 | 192),
            "Choose 96, 128 or 192 kb/s for audio"
        );
        Ok(())
    }

    fn audio_only(&self) -> bool {
        matches!(self.format, Format::M4a | Format::Mp3)
    }

    fn profile(&self, source: &Video) -> Result<(MediaEncodingProfile, &'static str)> {
        let (profile, ext) = match self.format {
            Format::Mp4 => (
                MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD1080p)?,
                ".mp4",
            ),
            Format::Wmv => (
                MediaEncodingProfile::CreateWmv(VideoEncodingQuality::HD720p)?,
                ".wmv",
            ),
            Format::M4a => (
                MediaEncodingProfile::CreateM4a(AudioEncodingQuality::High)?,
                ".m4a",
            ),
            Format::Mp3 => (
                MediaEncodingProfile::CreateMp3(AudioEncodingQuality::High)?,
                ".mp3",
            ),
        };
        if self.audio_only() {
            ensure!(
                source.audio.is_some(),
                "This video has no soundtrack to extract"
            );
        } else {
            let (w, h) = source.fit(self.size);
            ensure!(w >= 16 && h >= 16, "Video too narrow for this preset");
            let v = profile.Video()?;
            v.SetWidth(w)?;
            v.SetHeight(h)?;
            v.SetBitrate(self.video_kbps * 1000)?;
            let (n, d) = source.rate;
            let (n, d) = if d == 0 || n < d || n > d.saturating_mul(30) {
                (30, 1)
            } else {
                (n, d)
            };
            v.FrameRate()?.SetNumerator(n)?;
            v.FrameRate()?.SetDenominator(d)?;
            v.PixelAspectRatio()?.SetNumerator(1)?;
            v.PixelAspectRatio()?.SetDenominator(1)?;
        }
        let rate = self.audio_kbps * 1000;
        if !self.audio_only() && (!self.sound || source.audio.is_none()) {
            profile.SetAudio(None::<&AudioEncodingProperties>)?;
        } else {
            match self.format {
                Format::M4a | Format::Mp4 => {
                    profile.SetAudio(&AudioEncodingProperties::CreateAac(48_000, 2, rate)?)?
                }
                Format::Mp3 => {
                    profile.SetAudio(&AudioEncodingProperties::CreateMp3(44_100, 2, rate)?)?
                }
                Format::Wmv => {}
            }
        }
        Ok((profile, ext))
    }

    fn verify(&self, output: &StorageFile, source: &Video, progress: &Progress) -> Result<String> {
        let (ticks, description) = if self.audio_only() {
            let track = progress
                .wait(BackgroundAudioTrack::CreateFromFileAsync(output)?)
                .context("Cannot reopen the extracted soundtrack")?;
            let audio = track.GetAudioEncodingProperties()?;
            (
                track.OriginalDuration()?.Duration,
                format!("{} · {} Hz", audio.Subtype()?, audio.SampleRate()?),
            )
        } else {
            let video = Video::read(output, progress)?;
            ensure!(
                video.audio.is_some() == (self.sound && source.audio.is_some()),
                "Unexpected audio tracks in the encoded file"
            );
            (
                video.ticks,
                format!(
                    "{} × {} · {} · {}",
                    video.width,
                    video.height,
                    video.codec,
                    video.audio.as_deref().unwrap_or("Silent")
                ),
            )
        };
        ensure!(
            ticks > 0 && ticks.abs_diff(source.ticks) <= 5_000_000,
            "Duration check failed. No copy saved; try another profile"
        );
        Ok(description)
    }

    fn convert(&self, progress: &Arc<Progress>) -> Result<Value> {
        progress.check()?;
        let input = storage(&self.path)?;
        let source = Video::read(&input, progress)?;
        let (profile, ext) = self.profile(&source)?;
        let folder = self
            .folder
            .as_deref()
            .or_else(|| self.path.parent())
            .context("Choose a destination")?;
        let mut staged = tempfile::Builder::new()
            .prefix(".rusty-")
            .suffix(ext)
            .tempfile_in(folder)
            .context("Cannot stage a new file here. Choose another folder")?
            .into_temp_path();
        let details = {
            progress.check()?;
            let output = storage(&staged)?;
            let converter = MediaTranscoder::new()?;
            converter.SetAlwaysReencode(true)?;
            converter.SetTrimStopTime(TimeSpan {
                Duration: source.ticks,
            })?;
            let prep = progress
                .wait(converter.PrepareFileTranscodeAsync(&input, &output, &profile)?)
                .context("Windows could not prepare this conversion")?;
            if !prep.CanTranscode()? {
                match prep.FailureReason()? {
                    TranscodeFailureReason::CodecNotFound => {
                        bail!("A required Windows codec is missing")
                    }
                    TranscodeFailureReason::InvalidProfile => {
                        bail!("Try MP4 at HD or a lower bitrate")
                    }
                    _ => {
                        bail!("Cannot encode these streams. Check the profile and copy protection")
                    }
                }
            }
            progress.check()?;
            let action = prep.TranscodeAsync()?;
            let listener = Arc::clone(progress);
            let _ = action.SetProgress(&AsyncActionProgressHandler::<f64>::new(move |_, value| {
                listener.percent.store((*value as u32).min(98), Relaxed);
                Ok(())
            }));
            while action.Status()? == AsyncStatus::Started {
                if progress.stop.load(Relaxed) {
                    let _ = action.Cancel();
                    let _ = action.join();
                    bail!("Conversion cancelled");
                }
                thread::sleep(Duration::from_millis(60));
            }
            action
                .GetResults()
                .context("Windows encoding failed. Check your codecs and free space")?;
            progress.check()?;
            progress.percent.store(99, Relaxed);
            self.verify(&output, &source, progress)?
        };
        let bytes = fs::metadata(&staged)?.len();
        ensure!(bytes > 0, "No media was encoded");
        let stem = self.path.file_stem().context("Missing source name")?;
        let mut retries = 0;
        for i in 1..=10_000 {
            progress.check()?;
            let mut name = stem.to_owned();
            name.push(" - converted");
            if i > 1 {
                name.push(format!(" ({i})"));
            }
            name.push(ext);
            let path = folder.join(name);
            loop {
                progress.check()?;
                match staged.persist_noclobber(&path) {
                    Ok(()) => {
                        return Ok(
                            json!({"done": true, "cancelled": false, "path": path, "bytes": bytes, "details": details}),
                        );
                    }
                    Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {
                        staged = err.path;
                        break;
                    }
                    // The verification decoder may release its Windows sharing lock asynchronously.
                    Err(err) if err.error.raw_os_error() == Some(32) && retries < 40 => {
                        staged = err.path;
                        retries += 1;
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(err) => {
                        return Err(err.error)
                            .context("Could not save the copy. Choose another folder");
                    }
                }
            }
        }
        bail!("Too many copies with this name. Choose another folder")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;
    use windows::{Media::Editing::MediaTrimmingPreference, UI::Color};

    fn workspace() -> Result<tempfile::TempDir> {
        Ok(tempfile::Builder::new()
            .prefix(".fixture-")
            .tempdir_in(std::path::absolute("src")?)?)
    }

    fn finish(engine: &mut Engine) -> Result<Value> {
        let started = Instant::now();
        loop {
            let state = engine.handle(&json!({"op":"progress"}))?;
            if state["done"] == true {
                return Ok(state);
            }
            ensure!(started.elapsed() < Duration::from_secs(120), "Timed out");
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn fixture(path: &Path) -> Result<()> {
        with_media(|| {
            let movie = MediaComposition::new()?;
            movie.Clips()?.Append(&MediaClip::CreateFromColor(
                Color {
                    A: 255,
                    R: 12,
                    G: 135,
                    B: 204,
                },
                TimeSpan {
                    Duration: 20_000_000,
                },
            )?)?;
            let mut sound = b"RIFF".to_vec();
            let rate = 48_000u32;
            sound.extend((36 + 4 * rate).to_le_bytes());
            sound.extend(b"WAVEfmt ");
            sound.extend(16u32.to_le_bytes());
            sound.extend(1u16.to_le_bytes());
            sound.extend(1u16.to_le_bytes());
            sound.extend(rate.to_le_bytes());
            sound.extend((rate * 2).to_le_bytes());
            sound.extend(2u16.to_le_bytes());
            sound.extend(16u16.to_le_bytes());
            sound.extend(b"data");
            sound.extend((4 * rate).to_le_bytes());
            for i in 0..rate * 2 {
                let sample = (std::f32::consts::TAU * 440. * i as f32 / rate as f32).sin();
                sound.extend(((sample * 5000.) as i16).to_le_bytes());
            }
            let wav = path.with_extension("wav");
            fs::write(&wav, sound)?;
            movie
                .BackgroundAudioTracks()?
                .Append(&BackgroundAudioTrack::CreateFromFileAsync(&storage(&wav)?)?.join()?)?;
            fs::File::create_new(path)?;
            let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)?;
            profile.Video()?.SetWidth(800)?;
            profile.Video()?.SetHeight(450)?;
            let status = movie
                .RenderToFileWithProfileAsync(
                    &storage(path)?,
                    MediaTrimmingPreference::Precise,
                    &profile,
                )?
                .join()?;
            ensure!(
                status == TranscodeFailureReason::None,
                "Could not create synthetic media: {status:?}"
            );
            Ok(())
        })
    }

    #[test]
    fn converts_verified_video_and_audio_without_replacing_files() -> Result<()> {
        let dir = workspace()?;
        let path = dir.path().join("Test 旅.mp4");
        fixture(&path)?;
        let original = fs::read(&path)?;
        let occupied = dir.path().join("Test 旅 - converted.mp4");
        fs::write(&occupied, b"keep")?;
        let mut engine = Engine::default();
        let review =
            engine.handle(&json!({"op":"intake","paths":[path,path],"queued":[occupied]}))?;
        assert_eq!(review, json!([path]));
        let full = (0..128)
            .map(|n| dir.path().join(format!("{n}.mp4")))
            .collect::<Vec<_>>();
        assert!(
            engine
                .handle(&json!({"op":"intake","paths":[path],"queued":full}))
                .is_err()
        );
        engine.handle(&json!({"op":"inspect", "path":path}))?;
        let source = finish(&mut engine)?;
        assert_eq!(source["width"], 800);
        assert!(source["audio"].is_string());
        assert!(
            STANDARD
                .decode(source["frame"].as_str().context("Missing source frame")?)?
                .len()
                > 100
        );
        for ext in ["mp4", "wmv", "m4a", "mp3"] {
            let request = json!({"op":"convert", "path":path, "format":ext, "video_kbps":1200, "audio_kbps":128, "size":360, "sound":ext != "mp4"});
            engine.handle(&request)?;
            assert!(engine.handle(&request).is_err());
            let output = finish(&mut engine)?;
            assert!(output["path"].as_str().unwrap().ends_with(ext));
            assert!(output["bytes"].as_u64().unwrap() > 1000);
            if matches!(ext, "mp4" | "wmv") {
                engine.handle(&json!({"op":"inspect", "path":output["path"]}))?;
                let check = finish(&mut engine)?;
                assert_eq!(check["width"], 640);
                assert_eq!(check["audio"].is_null(), ext == "mp4");
            }
        }
        assert_eq!(fs::read(&path)?, original);
        assert_eq!(fs::read(occupied)?, b"keep");
        assert_eq!(fs::read_dir(dir.path())?.count(), 7);
        Ok(())
    }

    #[test]
    fn rejects_invalid_inputs_and_cleans_up_after_failure() -> Result<()> {
        let dir = workspace()?;
        let path = dir.path().join("broken.mp4");
        fs::write(&path, b"invalid")?;
        let mut engine = Engine::default();
        assert!(
            engine
                .handle(&json!({"op":"inspect","path":r"\\server\movie.mp4"}))
                .is_err()
        );
        assert!(
            engine
                .handle(&json!({"op":"intake","paths":[path, dir.path()]}))
                .is_err()
        );
        engine.handle(&json!({"op":"inspect","path":path}))?;
        assert!(finish(&mut engine).is_err());
        let mut request = json!({"op":"convert", "path":path, "format":"mp4", "video_kbps":1, "audio_kbps":128, "size":720, "sound":true});
        assert!(engine.handle(&request).is_err());
        request["video_kbps"] = json!(1200);
        engine.handle(&request)?;
        engine.handle(&json!({"op":"cancel"}))?;
        drop(engine);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        assert_eq!(fs::read(path)?, b"invalid");
        Ok(())
    }

    #[test]
    fn fits_portrait_anamorphic_and_small_sources() {
        let mut v = Video {
            width: 1080,
            height: 1920,
            aspect: 1.,
            rate: (0, 0),
            ticks: 1,
            codec: String::new(),
            audio: None,
        };
        assert_eq!(v.fit(720), (720, 1280));
        v.width = 720;
        v.height = 576;
        v.aspect = 16. / 15.;
        assert_eq!(v.fit(1080), (720, 540));
    }
}
