//! Catmull-Rom walkthrough camera paths and opt-in pure-Rust `vidr` MP4/AV1 video export.

use std::f64::consts::FRAC_PI_4;
#[cfg(feature = "video")]
use std::path::Path;
use std::path::PathBuf;

use aecr_view::{CameraKeyframe, CameraPath};

#[cfg(feature = "video")]
use crate::error::AppError;
#[cfg(feature = "video")]
use crate::state::AppState;

/// Encoding parameters for Catmull-Rom walkthrough MP4/AV1 export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalkthroughExportConfig {
    /// Output frame width in pixels (must be even and `>= 16`).
    pub width: u32,
    /// Output frame height in pixels (must be even and `>= 16`).
    pub height: u32,
    /// Output video frame rate in frames per second (`>= 1`).
    pub fps: u32,
    /// AV1 constant-quality quantizer target (`1..=63`; lower is higher visual quality).
    pub crf_cq: u8,
}

impl Default for WalkthroughExportConfig {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            fps: 24,
            crf_cq: 28,
        }
    }
}

/// Summary report emitted after exporting a walkthrough MP4/AV1 video file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalkthroughExportReport {
    /// Filesystem path of the written MP4/AV1 video file.
    pub output_path: PathBuf,
    /// Total number of video frames rendered and encoded.
    pub frame_count: usize,
    /// Output frame width in pixels.
    pub width: u32,
    /// Output frame height in pixels.
    pub height: u32,
    /// Output video frame rate in frames per second.
    pub fps: u32,
    /// Final file size in bytes written to disk.
    pub bytes_written: u64,
}

/// Returns a 4-keyframe Catmull-Rom orbit-and-approach spline framing the Meridian Pavilion.
#[must_use]
pub fn default_pavilion_camera_path() -> CameraPath {
    CameraPath {
        keyframes: vec![
            CameraKeyframe {
                time_sec: 0.0,
                eye: [26.0, -14.0, 12.0],
                target: [9.0, 6.0, 3.2],
                fov_y_rad: FRAC_PI_4,
            },
            CameraKeyframe {
                time_sec: 1.0,
                eye: [24.0, 16.0, 9.5],
                target: [9.0, 6.0, 3.2],
                fov_y_rad: FRAC_PI_4,
            },
            CameraKeyframe {
                time_sec: 2.0,
                eye: [-8.0, 20.0, 8.0],
                target: [9.0, 6.0, 3.2],
                fov_y_rad: FRAC_PI_4,
            },
            CameraKeyframe {
                time_sec: 3.0,
                eye: [15.0, -4.0, 4.5],
                target: [9.0, 6.0, 3.0],
                fov_y_rad: FRAC_PI_4,
            },
        ],
        closed_loop: false,
    }
}

/// Renders every sampled pose along `path` and encodes a playable ISO BMFF MP4/AV1 walkthrough
/// using pure-Rust `vidr` (`Rav1rEncoder::<CpuRuntime>` + `OutputMux::start_video`).
///
/// Restores `state.camera` before returning regardless of success or error.
///
/// # Errors
///
/// Returns [`AppError`] if `path` or `config` is invalid, frame rendering fails, AV1 encoding
/// fails, or writing the MP4 container to `out_path` fails.
#[cfg(feature = "video")]
pub fn export_walkthrough_mp4(
    state: &mut AppState,
    path: &CameraPath,
    out_path: &Path,
    config: &WalkthroughExportConfig,
) -> Result<WalkthroughExportReport, AppError> {
    let saved_camera = state.camera;
    let result = export_walkthrough_mp4_inner(state, path, out_path, config, saved_camera);
    state.camera = saved_camera;
    result
}

#[cfg(feature = "video")]
fn export_walkthrough_mp4_inner(
    state: &mut AppState,
    path: &CameraPath,
    out_path: &Path,
    config: &WalkthroughExportConfig,
    saved_camera: aecr_view::OrbitCamera,
) -> Result<WalkthroughExportReport, AppError> {
    use std::fs::OpenOptions;

    use numr::ops::{ChromaSiting, ColorMatrix, ColorRange, ConvLayout, YuvSpec};
    use numr::runtime::Runtime;
    use numr::runtime::cpu::{CpuDevice, CpuRuntime};
    use numr::tensor::Tensor;
    use vidr::Rational;
    use vidr::decode::{ChromaLocation, PixelFormat};
    use vidr::encode::rav1r::Rav1rEncoder;
    use vidr::encode::{
        ColorFacts, EncodeCodec, EncodeConfig, EncodeFrame, Encoder, Preset, RateControl,
    };
    use vidr::frame::from_rgb;
    use vidr::media::{OutputKind, OutputMux, VideoOutput};

    path.validate()?;
    if config.width < 16
        || config.height < 16
        || !config.width.is_multiple_of(2)
        || !config.height.is_multiple_of(2)
    {
        return Err(AppError::InvalidInput(format!(
            "walkthrough dimensions must be even and >= 16, got {}x{}",
            config.width, config.height
        )));
    }
    if config.fps == 0 {
        return Err(AppError::InvalidInput(
            "walkthrough fps must be >= 1".to_owned(),
        ));
    }
    if !(1..=63).contains(&config.crf_cq) {
        return Err(AppError::InvalidInput(format!(
            "walkthrough crf_cq must be in 1..=63, got {}",
            config.crf_cq
        )));
    }

    let duration_sec = path.duration_sec();
    if !duration_sec.is_finite() || duration_sec <= 0.0 {
        return Err(AppError::InvalidInput(
            "walkthrough camera path must have positive duration".to_owned(),
        ));
    }
    let t_start = path
        .keyframes
        .first()
        .ok_or_else(|| AppError::InvalidInput("walkthrough camera path is empty".to_owned()))?
        .time_sec;

    let frame_count = ((duration_sec * f64::from(config.fps)).round() as usize).max(2);
    let width_usize = usize::try_from(config.width)
        .map_err(|_| AppError::InvalidInput("walkthrough width exceeds usize".to_owned()))?;
    let height_usize = usize::try_from(config.height)
        .map_err(|_| AppError::InvalidInput("walkthrough height exceeds usize".to_owned()))?;

    let frame_rate = Rational::new(i64::from(config.fps), 1).map_err(|err| {
        AppError::InvalidInput(format!("invalid walkthrough fps rational: {err}"))
    })?;
    let time_base = Rational::new(1, u64::from(config.fps)).map_err(|err| {
        AppError::InvalidInput(format!("invalid walkthrough time_base rational: {err}"))
    })?;

    let mut encode_cfg = EncodeConfig::new(
        EncodeCodec::Av1,
        config.width,
        config.height,
        PixelFormat::Nv12,
        frame_rate,
        time_base,
    );
    encode_cfg.preset = Preset::P1;
    encode_cfg.rate_control = RateControl::VbrQuality { cq: config.crf_cq };
    encode_cfg.color = ColorFacts {
        matrix_coefficients: 1,
        transfer_characteristics: 1,
        colour_primaries: 1,
        full_range: false,
        chroma_location: Some(ChromaLocation::Left),
    };

    let mut encoder = Rav1rEncoder::<CpuRuntime>::new(encode_cfg)
        .map_err(|err| AppError::InvalidInput(format!("AV1 encoder init error: {err}")))?;

    let cpu_dev = CpuDevice::new();
    let cpu_client = CpuRuntime::default_client(&cpu_dev);
    let yuv_spec = YuvSpec::new(ColorMatrix::Bt709, ColorRange::Limited, ChromaSiting::Left);

    let mut packets = Vec::with_capacity(frame_count);
    let mut rgb_f32 = vec![0.0_f32; width_usize * height_usize * 3];

    for idx in 0..frame_count {
        let t = t_start + (idx as f64) / f64::from(config.fps);
        let sample = path.evaluate(t)?;
        state.camera = sample.to_orbit_camera(saved_camera.near, saved_camera.far)?;
        let rgba = state.render_viewport_frame_rgba8(config.width, config.height)?;
        if rgba.len() != width_usize * height_usize * 4 {
            return Err(AppError::Screenshot(format!(
                "unexpected RGBA8 frame byte count: expected {}, got {}",
                width_usize * height_usize * 4,
                rgba.len()
            )));
        }

        for (px, dst) in rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rgb_f32.as_chunks_mut::<3>().0.iter_mut())
        {
            dst[0] = f32::from(px[0]) / 255.0;
            dst[1] = f32::from(px[1]) / 255.0;
            dst[2] = f32::from(px[2]) / 255.0;
        }

        let rgb_tensor = Tensor::<CpuRuntime>::from_slice(
            &rgb_f32,
            &[1, height_usize, width_usize, 3],
            &cpu_dev,
        )
        .map_err(|err| AppError::InvalidInput(format!("RGB tensor creation error: {err}")))?;
        let planes = from_rgb(
            &cpu_client,
            &rgb_tensor,
            &yuv_spec,
            PixelFormat::Nv12,
            ConvLayout::Nhwc,
        )
        .map_err(|err| AppError::InvalidInput(format!("RGB to NV12 conversion error: {err}")))?;

        let pts = i64::try_from(idx)
            .map_err(|_| AppError::InvalidInput("frame PTS overflow".to_owned()))?;
        encoder
            .send(&EncodeFrame::from(&planes), pts, 1)
            .map_err(|err| AppError::InvalidInput(format!("AV1 encode send error: {err}")))?;
        while let Some(pkt) = encoder.receive() {
            packets.push(pkt);
        }
    }

    encoder
        .flush()
        .map_err(|err| AppError::InvalidInput(format!("AV1 encode flush error: {err}")))?;
    while let Some(pkt) = encoder.receive() {
        packets.push(pkt);
    }

    let config_record = encoder.config_record().map(<[u8]>::to_vec).ok_or_else(|| {
        AppError::InvalidInput("AV1 encoder produced no av1C config record".to_owned())
    })?;

    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(true)
        .open(out_path)?;

    let mut video = VideoOutput::new(
        EncodeCodec::Av1,
        config_record,
        config.width,
        config.height,
        time_base,
    );
    video.colour = encode_cfg.color;

    let mut mux = OutputMux::start_video(file, OutputKind::Mp4, video)
        .map_err(|err| AppError::InvalidInput(format!("MP4 mux start error: {err}")))?;
    for pkt in &packets {
        mux.write_video(pkt)
            .map_err(|err| AppError::InvalidInput(format!("MP4 mux write error: {err}")))?;
    }
    let _file = mux
        .finish()
        .map_err(|err| AppError::InvalidInput(format!("MP4 mux finish error: {err}")))?;

    let bytes_written = std::fs::metadata(out_path)?.len();
    Ok(WalkthroughExportReport {
        output_path: out_path.to_path_buf(),
        frame_count,
        width: config.width,
        height: config.height,
        fps: config.fps,
        bytes_written,
    })
}

#[cfg(test)]
mod tests {
    use super::{WalkthroughExportConfig, default_pavilion_camera_path};
    use crate::error::AppError;

    #[test]
    fn default_pavilion_path_has_four_valid_keyframes() -> Result<(), AppError> {
        let path = default_pavilion_camera_path();
        assert_eq!(path.keyframes.len(), 4);
        path.validate()?;
        let mid = path.evaluate(1.5)?;
        assert!(mid.eye.iter().all(|v| v.is_finite()));
        assert!(mid.target.iter().all(|v| v.is_finite()));
        let cfg = WalkthroughExportConfig::default();
        assert_eq!(cfg.width, 1280);
        assert_eq!(cfg.height, 720);
        assert_eq!(cfg.fps, 24);
        assert_eq!(cfg.crf_cq, 28);
        Ok(())
    }

    #[cfg(feature = "video")]
    #[test]
    fn export_walkthrough_mp4_writes_valid_av1_iso_bmff() -> Result<(), AppError> {
        use std::f64::consts::FRAC_PI_4;

        use aecr_view::{CameraKeyframe, CameraPath};

        use super::export_walkthrough_mp4;
        use crate::state::AppState;

        let mut state = AppState::with_demo_scene()?;
        let saved_cam = state.camera;
        let short_path = CameraPath {
            keyframes: vec![
                CameraKeyframe {
                    time_sec: 0.0,
                    eye: [24.0, -12.0, 11.0],
                    target: [9.0, 6.0, 3.2],
                    fov_y_rad: FRAC_PI_4,
                },
                CameraKeyframe {
                    time_sec: 0.5,
                    eye: [20.0, 12.0, 9.0],
                    target: [9.0, 6.0, 3.2],
                    fov_y_rad: FRAC_PI_4,
                },
            ],
            closed_loop: false,
        };
        let cfg = WalkthroughExportConfig {
            width: 320,
            height: 180,
            fps: 8,
            crf_cq: 36,
        };
        let out_path =
            std::env::temp_dir().join(format!("aec_studio_walkthrough_{}.mp4", std::process::id()));

        let report = export_walkthrough_mp4(&mut state, &short_path, &out_path, &cfg)?;
        assert_eq!(state.camera, saved_cam);
        assert_eq!(report.width, 320);
        assert_eq!(report.height, 180);
        assert_eq!(report.fps, 8);
        assert!(report.frame_count >= 4);
        assert!(report.bytes_written > 0);

        let bytes = std::fs::read(&out_path)?;
        let _ = std::fs::remove_file(&out_path);
        assert!(bytes.len() >= 12);
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(
            bytes.windows(4).any(|w| w == b"av01"),
            "MP4 output must contain an av01 sample entry box"
        );
        Ok(())
    }
}
