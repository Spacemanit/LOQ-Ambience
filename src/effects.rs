use crate::audio::AudioState;
use crate::color::Rgb;
use crate::config::{AudioPalette, Config, LampPos, LightMode};
use crate::matugen::MatugenTheme;

pub struct EffectsEngine {
    /// Temporally smoothed floating-point RGB per zone
    smoothed: Vec<[f32; 3]>,
}

impl EffectsEngine {
    pub fn new(lamp_count: usize) -> Self {
        Self {
            smoothed: vec![[0.0; 3]; lamp_count],
        }
    }

    pub fn resize(&mut self, lamp_count: usize) {
        if self.smoothed.len() != lamp_count {
            self.smoothed.resize(lamp_count, [0.0; 3]);
        }
    }

    /// Compute one frame of final RGB colors for all zones.
    #[allow(clippy::too_many_arguments)]
    pub fn render_frame(
        &mut self,
        cfg: &Config,
        lamps: &[LampPos],
        time_secs: f32,
        dt_secs: f32,
        ambient_raw: Option<&[Rgb]>,
        audio: &AudioState,
        matugen: &MatugenTheme,
    ) -> Vec<Rgb> {
        self.resize(lamps.len());

        let raw: Vec<Rgb> = match cfg.mode {
            LightMode::Ambient => {
                if let Some(samples) = ambient_raw {
                    samples
                        .iter()
                        .map(|&c| c.boost_saturation(cfg.saturation))
                        .collect()
                } else {
                    // Fallback subtle idle shimmer if compositor capture momentarily unavailable
                    lamps
                        .iter()
                        .map(|l| {
                            let t = (l.nx + (time_secs * 0.15).sin() * 0.25).clamp(0.0, 1.0);
                            Rgb::lerp(cfg.primary_color, cfg.secondary_color, t).scale(0.35)
                        })
                        .collect()
                }
            }
            LightMode::Static => vec![cfg.primary_color; lamps.len()],
            LightMode::Gradient => {
                let stops = [cfg.primary_color, cfg.secondary_color, cfg.accent_color];
                lamps
                    .iter()
                    .map(|l| Rgb::sample_gradient(&stops, l.nx))
                    .collect()
            }
            LightMode::Wave => {
                let phase = time_secs * cfg.speed * 0.35;
                if cfg.wave_rainbow {
                    lamps
                        .iter()
                        .map(|l| {
                            let hue = ((l.nx * 360.0 + l.ny * 45.0) - phase * 360.0).rem_euclid(360.0);
                            Rgb::from_hsv(hue, 0.95, 1.0)
                        })
                        .collect()
                } else {
                    let stops = [
                        cfg.primary_color,
                        cfg.secondary_color,
                        cfg.accent_color,
                        cfg.primary_color,
                    ];
                    lamps
                        .iter()
                        .map(|l| {
                            let t = (l.nx + l.ny * 0.18 - phase).rem_euclid(1.0);
                            Rgb::sample_gradient(&stops, t)
                        })
                        .collect()
                }
            }
            LightMode::Breathing => {
                let theta = time_secs * cfg.speed * 1.45;
                // Smooth ease-in-out breathing wave (0.12 .. 1.0)
                let wave = 0.5 * (1.0 - theta.cos());
                let level = 0.10 + 0.90 * wave.powf(1.3);
                // Slowly morph between primary and secondary across cycles
                let mix = 0.5 * (1.0 + (theta * 0.25).sin());
                let base = Rgb::lerp(cfg.primary_color, cfg.secondary_color, mix);
                lamps
                    .iter()
                    .map(|l| {
                        let spatial = 0.85 + 0.15 * ((l.nx * std::f32::consts::PI).sin());
                        base.scale((level * spatial).clamp(0.0, 1.0))
                    })
                    .collect()
            }
            LightMode::Matugen => {
                let stops = matugen.gradient_stops();
                let shimmer = if cfg.matugen_breathe {
                    0.78 + 0.22 * (0.5 * (1.0 + (time_secs * cfg.speed * 0.9).sin()))
                } else {
                    1.0
                };
                let drift = if cfg.matugen_breathe {
                    (time_secs * cfg.speed * 0.08).sin() * 0.15
                } else {
                    0.0
                };
                lamps
                    .iter()
                    .map(|l| {
                        let t = (l.nx + l.ny * 0.15 + drift).clamp(0.0, 1.0);
                        Rgb::sample_gradient(&stops, t).scale(shimmer)
                    })
                    .collect()
            }
            LightMode::Audio => render_audio_frame(cfg, lamps, time_secs, audio, matugen),
            LightMode::Off | LightMode::Hardware => vec![Rgb::BLACK; lamps.len()],
        };

        // Apply frame-rate-independent temporal smoothing for smooth Aura transitions
        let use_smoothing = matches!(
            cfg.mode,
            LightMode::Ambient | LightMode::Audio | LightMode::Matugen | LightMode::Static | LightMode::Gradient
        );
        let alpha = if !use_smoothing || cfg.smoothing <= 0.01 {
            1.0
        } else {
            // Convert smoothing (0..0.95) to frame-rate independent EMA alpha
            let tau = 0.02 + cfg.smoothing * 0.32;
            (1.0 - (-dt_secs.max(0.004) / tau).exp()).clamp(0.04, 1.0)
        };

        let mut out = Vec::with_capacity(lamps.len());
        for (i, &target) in raw.iter().enumerate() {
            let s = &mut self.smoothed[i];
            if matches!(cfg.mode, LightMode::Off | LightMode::Hardware) {
                *s = [0.0, 0.0, 0.0];
                out.push(Rgb::BLACK);
                continue;
            }
            s[0] += (target.r as f32 - s[0]) * alpha;
            s[1] += (target.g as f32 - s[1]) * alpha;
            s[2] += (target.b as f32 - s[2]) * alpha;

            let smoothed_rgb = Rgb::new(
                s[0].round().clamp(0.0, 255.0) as u8,
                s[1].round().clamp(0.0, 255.0) as u8,
                s[2].round().clamp(0.0, 255.0) as u8,
            );

            // Apply brightness + gamma (slightly gentler gamma for non-ambient modes)
            let gamma = if cfg.mode == LightMode::Ambient {
                cfg.gamma
            } else {
                1.35
            };
            out.push(smoothed_rgb.apply_brightness_and_gamma(cfg.brightness, gamma));
        }

        out
    }
}

fn audio_palette_color(palette: AudioPalette, frac: f32, time_secs: f32, matugen: &MatugenTheme) -> Rgb {
    match palette {
        AudioPalette::Glacial => {
            let stops = [
                Rgb::new(0x4f, 0x7c, 0xff),
                Rgb::new(0x87, 0xd7, 0xff),
                Rgb::new(0xd7, 0xaf, 0xff),
                Rgb::new(0xff, 0xaf, 0xd7),
            ];
            Rgb::sample_gradient(&stops, frac)
        }
        AudioPalette::Rainbow => {
            let hue = (frac * 320.0 + time_secs * 25.0).rem_euclid(360.0);
            Rgb::from_hsv(hue, 0.95, 1.0)
        }
        AudioPalette::Matugen => {
            let stops = matugen.gradient_stops();
            Rgb::sample_gradient(&stops, frac)
        }
        AudioPalette::Cyber => {
            let stops = [
                Rgb::new(0x00, 0xf5, 0xff),
                Rgb::new(0x7b, 0x2c, 0xbf),
                Rgb::new(0xff, 0x00, 0x80),
            ];
            Rgb::sample_gradient(&stops, frac)
        }
        AudioPalette::Fire => {
            let stops = [
                Rgb::new(0xff, 0x1e, 0x00),
                Rgb::new(0xff, 0x7b, 0x00),
                Rgb::new(0xff, 0xe1, 0x4d),
            ];
            Rgb::sample_gradient(&stops, frac)
        }
    }
}

fn render_audio_frame(
    cfg: &Config,
    lamps: &[LampPos],
    time_secs: f32,
    audio: &AudioState,
    matugen: &MatugenTheme,
) -> Vec<Rgb> {
    let nb = audio.bars.len();
    if nb == 0 {
        return vec![Rgb::BLACK; lamps.len()];
    }

    let bass: f32 = audio.bars.iter().take(4).sum::<f32>() / 4.0;

    lamps
        .iter()
        .map(|l| {
            // Map horizontal keyboard X to frequency band (low bass left -> crisp treble right)
            let band_idx = ((l.nx * (nb - 1) as f32).round() as usize).min(nb - 1);
            let band_val = (audio.bars[band_idx] * cfg.audio_gain).clamp(0.0, 1.0);
            let peak_val = (audio.peaks[band_idx] * cfg.audio_gain).clamp(0.0, 1.0);

            // Vertical meter feel across keyboard rows (bottom rows light first, upper rows light on louder hits)
            let row_thresh = (1.0 - l.ny) * 0.55;
            let bar_level = if audio.active {
                let direct = ((band_val - row_thresh) / (1.0 - row_thresh).max(0.2)).clamp(0.0, 1.0);
                let pulse = (bass * cfg.audio_gain * 0.35).clamp(0.0, 0.45);
                let spark = if peak_val > row_thresh + 0.12 { 0.25 } else { 0.0 };
                (direct.max(pulse) + spark).clamp(0.06, 1.0)
            } else {
                // Gentle ambient breathing halo when audio is silent (matching ArchBG)
                let wave = 0.5 + 0.5 * (l.nx * 5.0 + time_secs * 1.4).sin();
                0.08 + 0.12 * wave
            };

            let base = audio_palette_color(cfg.audio_palette, l.nx, time_secs, matugen);
            base.scale(bar_level)
        })
        .collect()
}
