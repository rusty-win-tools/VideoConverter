use crate::engine::{Format, Settings, Size};
use pulse_ui::{Palette, egui::*, small};

pub const TITLE: &str = "Convert videos";
pub const PICKER: &str = "Video files";
pub const ICON: &str = "\u{e714}";
pub const DROP: &str = "Drop videos here";
pub const INPUTS: &str = "MP4, MOV, WMV, AVI, MKV, WebM and more";
pub const HELP: &[(&str, &str)] = &[
    (
        "Choose a profile",
        "MP4 uses H.264 and AAC. WMV uses Windows Media Video and WMA. Turn off sound for a silent copy. To extract just the soundtrack choose M4A (AAC) or MP3. Extraction requires a video with audio.",
    ),
    (
        "Size and quality",
        "Select a maximum video size, then adjust the target bitrate. Higher rates normally retain more detail and create larger files. Portrait video fits a rotated box. The converter preserves aspect ratio, rounds to even dimensions and caps frame rate at 30 fps without enlarging the image.",
    ),
    (
        "Windows media support",
        "Input containers include MP4, M4V, MOV, WMV, AVI, MKV, WebM, 3GP and M2TS. The actual codecs must be installed. On Windows N, check the Media Feature Pack. For an unsupported profile try MP4 at HD with a lower bitrate. Protected media is not supported.",
    ),
    (
        "What is kept",
        "Output is a new encode, not a lossless copy. Expect one primary picture and at most one soundtrack; extra tracks, captions, chapters, HDR and metadata may not survive. The preview is a source frame, not playback. Windows may need time to stop an active transcode.",
    ),
];

pub fn show(ui: &mut Ui, t: Palette, settings: &mut Settings) {
    ComboBox::from_id_salt("format")
        .width(ui.available_width())
        .selected_text(settings.format.label())
        .show_ui(ui, |ui| {
            for format in [Format::Mp4, Format::Wmv, Format::M4a, Format::Mp3] {
                ui.selectable_value(&mut settings.format, format, format.label());
            }
        });
    if settings.format.audio_only() {
        ui.label(small(
            t,
            "Extract a stereo soundtrack without video. A source audio track is required.",
        ));
    } else {
        ui.label(small(t, "Maximum frame size"));
        ComboBox::from_id_salt("size")
            .width(ui.available_width())
            .selected_text(settings.size.label())
            .show_ui(ui, |ui| {
                for (size, rate) in [(Size::Small, 1200), (Size::Hd, 3500), (Size::FullHd, 6000)] {
                    if ui
                        .selectable_value(&mut settings.size, size, size.label())
                        .changed()
                    {
                        settings.video_kbps = rate;
                    }
                }
            });
        ui.label(small(t, "Fit without enlarging · up to 30 fps"));
        ui.label(small(t, "Target video bitrate"));
        ui.spacing_mut().slider_width = (ui.available_width() - 115.).max(70.);
        ui.add(
            Slider::new(&mut settings.video_kbps, 250..=20_000)
                .step_by(50.)
                .suffix(" kb/s"),
        );
        ui.separator();
        ui.checkbox(&mut settings.sound, "Keep sound if present");
    }
    if settings.format.audio_only() || settings.sound {
        if settings.format == Format::Wmv {
            ui.label(small(t, "WMA · Windows audio preset"));
        } else {
            let codec = if settings.format == Format::Mp3 {
                "MP3"
            } else {
                "AAC"
            };
            ui.label(small(t, format!("{codec} bitrate · kb/s")));
            ui.horizontal(|ui| {
                for rate in [96, 128, 192] {
                    ui.selectable_value(&mut settings.audio_kbps, rate, rate.to_string());
                }
            });
        }
    }
    ui.label(small(t, "Uses codecs installed in Windows."));
}
