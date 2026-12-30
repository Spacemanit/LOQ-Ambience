use crate::audio::AudioState;
use crate::color::Rgb;
use crate::config::{AudioPalette, Config, LampPos, LedEffect, LightMode};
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
            LightMode::Custom => render_custom_frame(cfg, lamps, time_secs),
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

            // Apply brightness + user-configured LED gamma consistently across all modes
            out.push(smoothed_rgb.apply_brightness_and_gamma(cfg.brightness, cfg.gamma));
        }

        out
    }
}

fn render_custom_frame(cfg: &Config, lamps: &[LampPos], time_secs: f32) -> Vec<Rgb> {
    let breath_theta = time_secs * cfg.speed * 1.45;
    let breath_wave = 0.5 * (1.0 - breath_theta.cos());
    let breath_level = 0.10 + 0.90 * breath_wave.powf(1.3);

    lamps
        .iter()
        .enumerate()
        .map(|(idx, lamp)| {
            let led = cfg.custom_led(idx);
            let br = led.brightness.clamp(0.0, 1.0);
            match led.effect {
                LedEffect::Off => Rgb::BLACK,
                LedEffect::Static => led.color.scale(br),
                LedEffect::Breathing => led.color.scale((br * breath_level).clamp(0.0, 1.0)),
                LedEffect::Rainbow => {
                    let hue = (time_secs * cfg.speed * 90.0 + lamp.nx * 180.0).rem_euclid(360.0);
                    Rgb::from_hsv(hue, 0.95, br)
                }
            }
        })
        .collect()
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
    let min_y = lamps.iter().map(|l| l.ny).fold(f32::INFINITY, f32::min);
    let max_y = lamps.iter().map(|l| l.ny).fold(f32::NEG_INFINITY, f32::max);
    let single_row = (max_y - min_y) < 0.05;
    let zone_count = lamps.len().max(1);

    lamps
        .iter()
        .enumerate()
        .map(|(idx, l)| {
            // Map horizontal keyboard X to frequency band (low bass left -> crisp treble right).
            // For single-row layouts (e.g. 4-zone keyboards), pool across each zone's full slice
            // of FFT bins so no frequency range is missed.
            let (band_val, peak_val) = if single_row && zone_count < nb {
                let start = (idx * nb) / zone_count;
                let end = (((idx + 1) * nb) / zone_count).max(start + 1).min(nb);
                let mut b_max = 0.0_f32;
                let mut b_sum = 0.0_f32;
                let mut p_max = 0.0_f32;
                for (&b, &p) in audio.bars[start..end].iter().zip(&audio.peaks[start..end]) {
                    b_sum += b;
                    if b > b_max {
                        b_max = b;
                    }
                    if p > p_max {
                        p_max = p;
                    }
                }
                let b_avg = b_sum / (end - start) as f32;
                (
                    ((b_avg * 0.55 + b_max * 0.45) * cfg.audio_gain).clamp(0.0, 1.0),
                    (p_max * cfg.audio_gain).clamp(0.0, 1.0),
                )
            } else {
                let band_idx = ((l.nx * (nb - 1) as f32).round() as usize).min(nb - 1);
                (
                    (audio.bars[band_idx] * cfg.audio_gain).clamp(0.0, 1.0),
                    (audio.peaks[band_idx] * cfg.audio_gain).clamp(0.0, 1.0),
                )
            };

            // Vertical meter feel across multi-row keyboards; full direct brightness on single-row keyboards
            let row_thresh = if single_row { 0.0 } else { (1.0 - l.ny) * 0.55 };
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hid::{default_24_zone_layout, default_4_zone_layout};

    #[test]
    fn effects_engine_renders_4_zone_and_24_zone_frames() {
        let mut engine = EffectsEngine::new(4);
        let mut cfg = Config::default();
        let matugen = MatugenTheme::default();
        let audio = AudioState {
            bars: vec![0.5; crate::audio::NUM_BANDS],
            peaks: vec![0.6; crate::audio::NUM_BANDS],
            active: true,
            status: "Live".to_string(),
        };

        let z4 = default_4_zone_layout();
        for &mode in LightMode::ALL {
            cfg.mode = mode;
            let frame = engine.render_frame(&cfg, &z4, 1.0, 0.033, None, &audio, &matugen);
            assert_eq!(frame.len(), 4);
        }

        let z24 = default_24_zone_layout();
        for &mode in LightMode::ALL {
            cfg.mode = mode;
            let frame = engine.render_frame(&cfg, &z24, 1.0, 0.033, None, &audio, &matugen);
            assert_eq!(frame.len(), 24);
        }
    }

    #[test]
    fn gamma_applies_outside_ambient_mode() {
        let z4 = default_4_zone_layout();
        let matugen = MatugenTheme::default();
        let audio = AudioState::default();

        let mut cfg_low_gamma = Config {
            mode: LightMode::Static,
            primary_color: Rgb::new(128, 128, 128),
            brightness: 1.0,
            smoothing: 0.0,
            gamma: 1.0,
            ..Config::default()
        };
        let mut e1 = EffectsEngine::new(4);
        let f1 = e1.render_frame(&cfg_low_gamma, &z4, 0.0, 0.033, None, &audio, &matugen);

        cfg_low_gamma.gamma = 2.4;
        let mut e2 = EffectsEngine::new(4);
        let f2 = e2.render_frame(&cfg_low_gamma, &z4, 0.0, 0.033, None, &audio, &matugen);

        assert!(f2[0].r < f1[0].r);
    }

    #[test]
    fn custom_mode_renders_individual_leds_and_effects() {
        let z4 = default_4_zone_layout();
        let matugen = MatugenTheme::default();
        let audio = AudioState::default();

        let mut cfg = Config {
            mode: LightMode::Custom,
            brightness: 1.0,
            gamma: 1.0,
            smoothing: 0.0,
            ..Config::default()
        };
        cfg.ensure_custom_leds(4);
        cfg.custom_leds[0] = crate::config::CustomLedConfig {
            color: Rgb::new(200, 0, 0),
            brightness: 1.0,
            effect: LedEffect::Static,
        };
        cfg.custom_leds[1] = crate::config::CustomLedConfig {
            color: Rgb::new(0, 200, 0),
            brightness: 0.5,
            effect: LedEffect::Static,
        };
        cfg.custom_leds[2] = crate::config::CustomLedConfig {
            color: Rgb::new(0, 0, 200),
            brightness: 1.0,
            effect: LedEffect::Off,
        };
        cfg.custom_leds[3] = crate::config::CustomLedConfig {
            color: Rgb::new(255, 255, 255),
            brightness: 1.0,
            effect: LedEffect::Rainbow,
        };

        let mut engine = EffectsEngine::new(4);
        let frame = engine.render_frame(&cfg, &z4, 0.5, 0.033, None, &audio, &matugen);
        assert_eq!(frame[0], Rgb::new(200, 0, 0));
        assert_eq!(frame[1], Rgb::new(0, 100, 0));
        assert_eq!(frame[2], Rgb::BLACK);
        assert_ne!(frame[3], Rgb::BLACK);
    }
}
