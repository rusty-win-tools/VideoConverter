use crate::{Export, Plan, Progress, input_size, publish};
use anyhow::{Context, Result, bail, ensure};
use pulse_ui::{bytes, egui::ColorImage};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::Duration,
};
use windows::{
    Foundation::TimeSpan,
    Graphics::Imaging::{
        BitmapAlphaMode, BitmapDecoder, BitmapPixelFormat, BitmapTransform, ColorManagementMode,
        ExifOrientationMode,
    },
    Media::{
        Editing::{BackgroundAudioTrack, MediaClip, MediaComposition, VideoFramePrecision},
        MediaProperties::{
            AudioEncodingProperties, AudioEncodingQuality, MediaEncodingProfile,
            VideoEncodingQuality,
        },
        Transcoding::{MediaTranscoder, TranscodeFailureReason},
    },
    Storage::StorageFile,
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{HSTRING, RuntimeType},
};
use windows_future::{
    AsyncActionProgressHandler, AsyncStatus, IAsyncActionWithProgress, IAsyncOperation,
};

pub const EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "wmv", "avi", "mkv", "webm", "3gp", "m2ts",
];

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Format {
    #[default]
    Mp4,
    Wmv,
    M4a,
    Mp3,
}

impl Format {
    pub fn audio_only(self) -> bool {
        matches!(self, Self::M4a | Self::Mp3)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4 => "MP4 · H.264",
            Self::Wmv => "WMV · Windows Media",
            Self::M4a => "M4A · AAC audio",
            Self::Mp3 => "MP3 · Audio only",
        }
    }
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Size {
    Small,
    Hd,
    #[default]
    FullHd,
}

impl Size {
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "Compact · 640 × 360",
            Self::Hd => "HD · 1280 × 720",
            Self::FullHd => "Full HD · 1920 × 1080",
        }
    }

    fn bounds(self) -> (u32, u32) {
        match self {
            Self::Small => (640, 360),
            Self::Hd => (1280, 720),
            Self::FullHd => (1920, 1080),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Settings {
    pub format: Format,
    pub size: Size,
    pub video_kbps: u32,
    pub audio_kbps: u32,
    pub sound: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format: Format::Mp4,
            size: Size::FullHd,
            video_kbps: 6000,
            audio_kbps: 128,
            sound: true,
        }
    }
}

impl Settings {
    pub fn extension(&self) -> &'static str {
        match self.format {
            Format::Mp4 => "mp4",
            Format::Wmv => "wmv",
            Format::M4a => "m4a",
            Format::Mp3 => "mp3",
        }
    }

    fn profile(self, source: &Movie) -> Result<MediaEncodingProfile> {
        let audio = self.audio_kbps.clamp(96, 192) * 1000;
        let profile = match self.format {
            Format::Mp4 => MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD1080p)?,
            Format::Wmv => MediaEncodingProfile::CreateWmv(VideoEncodingQuality::HD720p)?,
            Format::Mp3 => MediaEncodingProfile::CreateMp3(AudioEncodingQuality::High)?,
            Format::M4a => MediaEncodingProfile::CreateM4a(AudioEncodingQuality::High)?,
        };
        if self.format.audio_only() {
            ensure!(
                source.audio.is_some(),
                "No audio track to extract. Choose MP4 or WMV instead"
            );
        } else {
            let (width, height) = source.fit(self.size.bounds());
            ensure!(
                width >= 16 && height >= 16,
                "Video is too narrow for this preset. Try a larger frame size"
            );
            let video = profile.Video()?;
            video.SetWidth(width)?;
            video.SetHeight(height)?;
            video.SetBitrate(self.video_kbps.clamp(250, 20_000) * 1000)?;
            let (num, den) = source.fps;
            let (num, den) = if den == 0 || num < den || num > den.saturating_mul(30) {
                (30, 1)
            } else {
                (num, den)
            };
            video.FrameRate()?.SetNumerator(num)?;
            video.FrameRate()?.SetDenominator(den)?;
            video.PixelAspectRatio()?.SetNumerator(1)?;
            video.PixelAspectRatio()?.SetDenominator(1)?;
        }
        if !self.format.audio_only() && (!self.sound || source.audio.is_none()) {
            profile.SetAudio(None::<&AudioEncodingProperties>)?;
        } else {
            match self.format {
                Format::Mp4 | Format::M4a => {
                    profile.SetAudio(&AudioEncodingProperties::CreateAac(48_000, 2, audio)?)?;
                }
                Format::Mp3 => {
                    profile.SetAudio(&AudioEncodingProperties::CreateMp3(44_100, 2, audio)?)?;
                }
                Format::Wmv => {} // Keep the matching WMA properties supplied by Windows.
            }
        }
        Ok(profile)
    }
}

fn clock(ticks: i64) -> String {
    let tenths = ticks / 1_000_000;
    format!(
        "{:02}:{:02}:{:02}.{}",
        tenths / 36000,
        tenths / 600 % 60,
        tenths / 10 % 60,
        tenths % 10
    )
}

fn runtime<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // All Windows media references live inside work, not on the GUI thread.
            unsafe { RoUninitialize() }
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
        .context("Cannot initialize Windows media services. Check your Windows media features")?;
    let _apartment = Apartment;
    work()
}

fn wait<T: RuntimeType>(op: IAsyncOperation<T>, progress: &Progress) -> Result<T> {
    while op.Status()? == AsyncStatus::Started {
        if progress.canceled() {
            let _ = op.Cancel();
            let _ = op.join();
            bail!("Canceled");
        }
        thread::sleep(Duration::from_millis(15));
    }
    progress.check()?;
    Ok(op.GetResults()?)
}

fn storage(path: &Path, progress: &Progress) -> Result<StorageFile> {
    wait(
        StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?,
        progress,
    )
    .context("Windows could not open the local file")
}

struct Movie {
    width: u32,
    height: u32,
    pixel_ratio: f64,
    ticks: i64,
    fps: (u32, u32),
    codec: String,
    audio: Option<String>,
}

impl Movie {
    fn read(file: &StorageFile, progress: &Progress) -> Result<(Self, MediaClip)> {
        let opening = MediaClip::CreateFromFileAsync(file)
            .context("Windows cannot open this video. Check media features and installed codecs")?;
        let clip = wait(opening, progress)
            .context("Cannot decode video. Check the file, Windows Media Feature Pack and installed codecs, or try an H.264 MP4")?;
        let ticks = clip.OriginalDuration()?.Duration;
        let video = clip
            .GetVideoEncodingProperties()
            .context("Choose a file with a video track")?;
        let (width, height) = (video.Width()?, video.Height()?);
        ensure!(
            width > 0 && height > 0 && ticks > 0,
            "Missing video frames or duration"
        );
        let rate = video.FrameRate()?;
        let ratio = video.PixelAspectRatio()?;
        let pixel_ratio = match (ratio.Numerator()?, ratio.Denominator()?) {
            (0, _) | (_, 0) => 1.0,
            (a, b) => f64::from(a) / f64::from(b),
        };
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
        Ok((
            Self {
                width,
                height,
                pixel_ratio,
                ticks,
                fps: (rate.Numerator()?, rate.Denominator()?),
                codec: video.Subtype()?.to_string_lossy(),
                audio,
            },
            clip,
        ))
    }

    fn fit(&self, (long, short): (u32, u32)) -> (u32, u32) {
        let width = f64::from(self.width) * self.pixel_ratio;
        let height = f64::from(self.height);
        let (x, y) = if width >= height {
            (long, short)
        } else {
            (short, long)
        };
        let scale =
            (f64::from(x.min(self.width)) / width).min(f64::from(y.min(self.height)) / height);
        let even = |n: f64, cap: u32| (((n * scale / 2.).round() as u32) * 2).min(cap & !1);
        (even(width, self.width), even(height, self.height))
    }

    fn frame(&self, clip: MediaClip, progress: &Progress) -> Result<ColorImage> {
        let composition = MediaComposition::new()?;
        composition.Clips()?.Append(&clip)?;
        let (w, h) = self.fit((400, 250));
        let frame = wait(
            composition.GetThumbnailAsync(
                TimeSpan {
                    Duration: self.ticks / 4,
                },
                w.max(2) as i32,
                h.max(2) as i32,
                VideoFramePrecision::NearestFrame,
            )?,
            progress,
        )?;
        let decoder = wait(BitmapDecoder::CreateAsync(&frame)?, progress)?;
        let size = [
            decoder.PixelWidth()? as usize,
            decoder.PixelHeight()? as usize,
        ];
        ensure!(
            size.iter().all(|n| (1..=400).contains(n)),
            "Unexpected preview size"
        );
        let data = wait(
            decoder.GetPixelDataTransformedAsync(
                BitmapPixelFormat::Rgba8,
                BitmapAlphaMode::Straight,
                &BitmapTransform::new()?,
                ExifOrientationMode::IgnoreExifOrientation,
                ColorManagementMode::DoNotColorManage,
            )?,
            progress,
        )?
        .DetachPixelData()?;
        ensure!(
            data.len() == size[0] * size[1] * 4,
            "Incomplete preview frame"
        );
        Ok(ColorImage::from_rgba_unmultiplied(size, &data))
    }
}

pub struct Preview {
    pub pixels: Option<ColorImage>,
    pub summary: String,
    pub details: String,
    source: Movie,
}

impl Preview {
    pub fn target(&self, settings: &Settings) -> String {
        let format = settings.extension().to_ascii_uppercase();
        if settings.format.audio_only() {
            if self.source.audio.is_none() {
                return "No audio to extract".into();
            }
            return format!("{format} · {} kb/s", settings.audio_kbps);
        }
        let (w, h) = self.source.fit(settings.size.bounds());
        let sound = if self.source.audio.is_some() && settings.sound {
            if settings.format == Format::Mp4 {
                "AAC"
            } else {
                "WMA"
            }
        } else {
            "silent"
        };
        format!("{format} · {w} × {h} · {sound}")
    }
}

pub fn inspect(path: &Path, progress: &Progress) -> Result<Preview> {
    progress.at("Reading", 1)?;
    let size = input_size(path)?;
    runtime(|| {
        let (source, clip) = Movie::read(&storage(path, progress)?, progress)?;
        let summary = format!(
            "{} · {} × {} · {}",
            clock(source.ticks),
            source.width,
            source.height,
            bytes(size)
        );
        let (num, den) = source.fps;
        let mut details = format!(
            "{} · {}",
            source.codec,
            source.audio.as_deref().unwrap_or("No audio")
        );
        if num > 0 && den > 0 {
            details.push_str(&format!(" · {:.2} fps", f64::from(num) / f64::from(den)));
        }
        progress.at("Preview", 50)?;
        let pixels = source.frame(clip, progress).ok();
        progress.check()?;
        Ok(Preview {
            pixels,
            summary,
            details,
            source,
        })
    })
}

fn transcode(
    input: &StorageFile,
    output: &StorageFile,
    ticks: i64,
    profile: &MediaEncodingProfile,
    progress: &Progress,
) -> Result<()> {
    let converter = MediaTranscoder::new().context("Windows Media Transcoder is unavailable")?;
    converter.SetAlwaysReencode(true)?;
    // Some encoders pad the final frame on short clips without a precise stop time.
    converter.SetTrimStopTime(TimeSpan { Duration: ticks })?;
    progress.at("Preparing", 4)?;
    let preparation = converter
        .PrepareFileTranscodeAsync(input, output, profile)
        .context("Cannot prepare this codec profile. Try MP4 or check the installed codecs")?;
    let prepared = wait(preparation, progress)
        .context("Cannot start conversion. Check the installed codecs or try a different format")?;
    if !prepared.CanTranscode()? {
        match prepared.FailureReason()? {
            TranscodeFailureReason::CodecNotFound => {
                bail!("A required codec is missing. Check Windows media features or try MP4")
            }
            TranscodeFailureReason::InvalidProfile => {
                bail!("Windows rejected this output profile. Try MP4 at HD or a lower bitrate")
            }
            reason => bail!(
                "Windows cannot convert these streams (code {}). Try another format or check for copy protection",
                reason.0
            ),
        }
    }
    progress.at("Encoding", 5)?;
    monitor(prepared.TranscodeAsync()?, progress)
}

fn monitor(action: IAsyncActionWithProgress<f64>, progress: &Progress) -> Result<()> {
    let percent = Arc::new(AtomicU32::new(0));
    let latest = percent.clone();
    let _ = action.SetProgress(&AsyncActionProgressHandler::<f64>::new(move |_, value| {
        latest.store((*value as u32).min(100), Ordering::Relaxed);
        Ok(())
    }));
    while action.Status()? == AsyncStatus::Started {
        let current = (5 + percent.load(Ordering::Relaxed) * 90 / 100) as u8;
        if progress.at("Encoding", current).is_err() {
            let _ = action.Cancel();
            let _ = action.join();
            bail!("Canceled");
        }
        thread::sleep(Duration::from_millis(60));
    }
    action
        .GetResults()
        .context("Windows encoding failed. Check the selected codec, size and free disk space")?;
    progress.check()
}

fn verify(
    file: &StorageFile,
    source: &Movie,
    settings: Settings,
    progress: &Progress,
) -> Result<String> {
    progress.at("Verifying", 96)?;
    let (ticks, description) = if settings.format.audio_only() {
        let track = wait(BackgroundAudioTrack::CreateFromFileAsync(file)?, progress)
            .context("Cannot reopen the extracted audio")?;
        let duration = track.OriginalDuration()?.Duration;
        let properties = track.GetAudioEncodingProperties()?;
        (
            duration,
            format!(
                "{} · {} Hz",
                properties.Subtype()?,
                properties.SampleRate()?
            ),
        )
    } else {
        let (result, _) = Movie::read(file, progress)?;
        ensure!(
            result.audio.is_some() == (source.audio.is_some() && settings.sound),
            "The output audio tracks did not match the request. Nothing saved"
        );
        let sound = result.audio.as_deref().unwrap_or("silent");
        (
            result.ticks,
            format!(
                "{} × {} · {} · {sound}",
                result.width, result.height, result.codec
            ),
        )
    };
    ensure!(
        ticks > 0 && ticks.abs_diff(source.ticks) <= 5_000_000,
        "Duration changed from {} to {}. No copy saved; try another profile",
        clock(source.ticks),
        clock(ticks)
    );
    Ok(format!(
        "{} · {description} · {}",
        settings.extension().to_ascii_uppercase(),
        clock(ticks)
    ))
}

pub fn convert(path: &Path, plan: &Plan, progress: &Progress) -> Result<Export> {
    progress.at("Reading", 1)?;
    input_size(path)?;
    runtime(|| {
        let input = storage(path, progress)?;
        let (source, _) = Movie::read(&input, progress)?;
        let profile = plan.settings.profile(&source)?;
        let staged = plan.stage(path)?.into_temp_path();
        let details = {
            let output = storage(&staged, progress)?;
            transcode(&input, &output, source.ticks, &profile, progress)?;
            verify(&output, &source, plan.settings, progress)?
        };
        publish(staged, path, details, progress)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace;
    use std::fs;
    use windows::{Media::Editing::MediaTrimmingPreference, UI::Color};

    fn soundtrack(path: &Path) -> Result<()> {
        let rate = 48_000u32;
        let data = 2 * rate * 2;
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + data).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(rate.to_le_bytes());
        wav.extend((rate * 2).to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(data.to_le_bytes());
        for i in 0..rate * 2 {
            let phase = std::f32::consts::TAU * 440. * i as f32 / rate as f32;
            wav.extend(((phase.sin() * 5000.) as i16).to_le_bytes());
        }
        Ok(fs::write(path, wav)?)
    }

    fn fixture(path: &Path) -> Result<()> {
        runtime(|| {
            let p = Progress::default();
            let movie = MediaComposition::new()?;
            for (red, blue) in [(255, 0), (0, 255)] {
                let color = Color {
                    A: 255,
                    R: red,
                    G: 0,
                    B: blue,
                };
                movie.Clips()?.Append(&MediaClip::CreateFromColor(
                    color,
                    TimeSpan {
                        Duration: 10_000_000,
                    },
                )?)?;
            }
            let wav = path.with_extension("wav");
            soundtrack(&wav)?;
            let sound = BackgroundAudioTrack::CreateFromFileAsync(&storage(&wav, &p)?)?.join()?;
            movie.BackgroundAudioTracks()?.Append(&sound)?;
            let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)?;
            profile.Video()?.SetWidth(960)?;
            profile.Video()?.SetHeight(540)?;
            fs::File::create_new(path)?;
            let reason = movie
                .RenderToFileWithProfileAsync(
                    &storage(path, &p)?,
                    MediaTrimmingPreference::Precise,
                    &profile,
                )?
                .join()?;
            ensure!(
                reason == TranscodeFailureReason::None,
                "Synthetic fixture failed: {reason:?}"
            );
            Ok(())
        })
    }

    #[test]
    fn native_formats_and_soundtrack_round_trip() -> Result<()> {
        let root = workspace();
        let path = root.path().join("Colour 旅.mp4");
        fixture(&path)?;
        let original = fs::read(&path)?;
        let p = Progress::default();
        let preview = inspect(&path, &p)?;
        assert!(preview.source.audio.is_some());
        assert!(preview.source.ticks.abs_diff(20_000_000) < 1_000_000);
        assert!(preview.pixels.as_ref().unwrap()[(50, 50)].r() > 200);
        let folder = root.path().join("Exports");
        fs::create_dir(&folder)?;
        let occupied = folder.join("Colour 旅 - converted.mp4");
        fs::write(&occupied, b"existing")?;
        for format in [Format::Mp4, Format::M4a, Format::Mp3, Format::Wmv] {
            let plan = Plan {
                folder: Some(folder.clone()),
                settings: Settings {
                    format,
                    size: Size::Small,
                    video_kbps: 1_200,
                    ..Settings::default()
                },
            };
            let export = convert(&path, &plan, &p).with_context(|| format!("{format:?}"))?;
            assert!(export.bytes > 1000);
            assert_eq!(export.bytes, fs::metadata(&export.path)?.len());
            assert_eq!(export.path.parent(), Some(folder.as_path()));
            assert_eq!(export.path.extension().unwrap(), plan.settings.extension());
            if format.audio_only() {
                runtime(|| {
                    let track =
                        BackgroundAudioTrack::CreateFromFileAsync(&storage(&export.path, &p)?)?
                            .join()?;
                    assert!(track.OriginalDuration()?.Duration.abs_diff(20_000_000) < 2_500_000);
                    let audio = track.GetAudioEncodingProperties()?;
                    assert_eq!(audio.ChannelCount()?, 2);
                    let codec = if format == Format::M4a { "AAC" } else { "MP3" };
                    assert_eq!(audio.Subtype()?.to_string_lossy(), codec);
                    Ok(())
                })?;
            } else {
                let result = inspect(&export.path, &p)?;
                assert_eq!((result.source.width, result.source.height), (640, 360));
                assert!(result.source.audio.is_some());
                assert!(result.pixels.unwrap()[(50, 50)].r() > 200);
            }
        }
        let muted = convert(
            &path,
            &Plan {
                settings: Settings {
                    sound: false,
                    ..Settings::default()
                },
                ..Plan::default()
            },
            &p,
        )?;
        assert!(inspect(&muted.path, &p)?.source.audio.is_none());
        let silent_input = convert(&muted.path, &Plan::default(), &p)?;
        assert!(inspect(&silent_input.path, &p)?.source.audio.is_none());
        let audio = Plan {
            settings: Settings {
                format: Format::M4a,
                ..Settings::default()
            },
            ..Plan::default()
        };
        assert!(
            convert(&muted.path, &audio, &p)
                .unwrap_err()
                .to_string()
                .contains("No audio")
        );
        runtime(|| {
            let plan = Plan::default();
            let canceled = Progress::default();
            let staged = plan.stage(&path)?.into_temp_path();
            let converter = MediaTranscoder::new()?;
            converter.SetAlwaysReencode(true)?;
            let job = converter
                .PrepareFileTranscodeAsync(
                    &storage(&path, &p)?,
                    &storage(&staged, &p)?,
                    &plan.settings.profile(&preview.source)?,
                )?
                .join()?;
            let action = job.TranscodeAsync()?;
            canceled.cancel();
            assert!(monitor(action, &canceled).is_err());
            Ok(())
        })?;
        assert_eq!(fs::read(path)?, original);
        assert_eq!(fs::read(occupied)?, b"existing");
        assert_eq!(fs::read_dir(folder)?.count(), 5);
        assert_eq!(fs::read_dir(root.path())?.count(), 5);
        Ok(())
    }

    #[test]
    fn rejects_damaged_media_and_discards_unpublished_copies() -> Result<()> {
        let root = workspace();
        let source = root.path().join("broken.mp4");
        fs::write(&source, b"not a movie")?;
        let plan = Plan::default();
        let progress = Progress::default();
        assert!(convert(&source, &plan, &progress).is_err());
        let stage = plan.stage(&source)?.into_temp_path();
        fs::write(&stage, b"partial")?;
        progress.cancel();
        assert!(publish(stage, &source, String::new(), &progress).is_err());
        assert!(convert(&source, &plan, &progress).is_err());
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        assert_eq!(fs::read(source)?, b"not a movie");
        Ok(())
    }

    #[test]
    fn fits_portrait_and_non_square_video_without_stretching() {
        let mut source = Movie {
            width: 1080,
            height: 1920,
            pixel_ratio: 1.,
            ticks: 0,
            fps: (0, 0),
            codec: String::new(),
            audio: None,
        };
        assert_eq!(source.fit(Size::Hd.bounds()), (720, 1280));
        source.width = 720;
        source.height = 576;
        source.pixel_ratio = 16. / 15.;
        assert_eq!(source.fit(Size::FullHd.bounds()), (720, 540));
    }
}
