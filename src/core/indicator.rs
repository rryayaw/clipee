pub const WIDTH: u32 = 177;
pub const HEIGHT: u32 = 80;
pub const DURATION: u32 = 2200;
const MARK: &[u8; 144 * 144] = include_bytes!(concat!(env!("OUT_DIR"), "/indicator.alpha"));
const HOLD: u32 = 628;
const EXIT: u32 = 1710;
const POSES: [(u32, [f32; 3]); 13] = [
    (0, [20.0, 1.42, 0.76]),
    (130, [14.0, 1.22, 0.92]),
    (205, [0.0, 1.0, 1.08]),
    (264, [-23.0, 1.09, 0.77]),
    (365, [15.0, 0.94, 1.20]),
    (452, [-8.0, 1.02, 0.94]),
    (534, [4.0, 1.0, 1.04]),
    (HOLD, [0.0, 1.0, 1.0]),
    (EXIT, [0.0, 1.0, 1.0]),
    (1840, [14.0, 0.94, 0.91]),
    (1940, [-19.0, 1.20, 1.06]),
    (2070, [-14.0, 1.44, 0.79]),
    (DURATION, [0.0, 1.0, 1.0]),
];

fn smooth(value: f32) -> f32 {
    value * value * (3.0 - 2.0 * value)
}

struct Frame {
    left: f32,
    top: f32,
    lean: f32,
    stretch: f32,
    rise: f32,
    text_shift: f32,
    opacity: f32,
}

impl Frame {
    fn at(ms: u32) -> Self {
        let progress = |start: u32, end: u32| {
            (ms.saturating_sub(start) as f32 / (end - start) as f32).min(1.0)
        };
        let approach = progress(0, 213);
        let index = POSES
            .partition_point(|&(time, _)| time < ms)
            .clamp(1, POSES.len() - 1);
        let (start, before) = POSES[index - 1];
        let (end, after) = POSES[index];
        let mix = smooth(progress(start, end));
        let [lean, stretch, rise] =
            std::array::from_fn(|index| before[index] + mix * (after[index] - before[index]));
        Self {
            left: 172.0 * (1.0 - approach).powf(1.55) + 6.0 * smooth(progress(EXIT, 1840))
                - 212.0 * progress(1840, 2160).powf(1.85),
            top: -7.0 * (approach * std::f32::consts::PI).sin(),
            lean,
            stretch,
            rise,
            text_shift: 17.0 * (1.0 - progress(307, 558)).powi(3),
            opacity: smooth(progress(310, 478)),
        }
    }

    fn bend(&self, altitude: f32) -> f32 {
        self.lean * altitude.clamp(0.0, 1.0).powf(1.8)
    }
}

pub struct Label {
    pub width: usize,
    pub alpha: Vec<u8>,
}

pub struct Renderer {
    width: usize,
    scale: f32,
    label: Label,
    shadow: Vec<u8>,
    scratch: Vec<u8>,
}

impl Renderer {
    pub fn new(width: usize, height: usize, scale: f32, label: Label) -> Self {
        Self {
            width,
            scale,
            label,
            shadow: vec![0; width * height],
            scratch: vec![0; width * height],
        }
    }

    pub fn paint(&mut self, pixels: &mut [u32], elapsed: u32, animate: bool) -> Option<u32> {
        if elapsed >= DURATION {
            return None;
        }
        pixels.fill(0);
        let frame = Frame::at(if animate { elapsed } else { HOLD });
        let scale = self.scale;
        let height = pixels.len() / self.width;
        let text_left = self.width as f32 + (frame.left - 22.0) * scale - self.label.width as f32;
        let center = height as f32 + (frame.top - 36.0) * scale;
        let mark_center = text_left - 23.0 * scale;
        let unit = 28.0 * scale / 72.0;
        let foot = center + 25.0 * unit;
        let text_top =
            (center - (self.label.alpha.len() / self.label.width) as f32 / 2.0).round() as i32;
        let shift = (frame.text_shift * scale).round() as usize;
        for (row, line) in pixels.chunks_exact_mut(self.width).enumerate() {
            let altitude = (foot - row as f32) / (50.0 * unit * frame.rise);
            if (0.0..=1.1).contains(&altitude) {
                let axis = mark_center + unit * frame.bend(altitude);
                let start = (axis - 36.0 * unit * frame.stretch).floor().max(0.0) as usize;
                let end = (axis + 36.0 * unit * frame.stretch).ceil().max(0.0) as usize;
                for (column, pixel) in line.iter_mut().enumerate().take(end).skip(start) {
                    let mut total = 0;
                    for vertical in [0.25, 0.75] {
                        let source_row = (122.0
                            + 2.0 * (row as f32 + vertical - foot) / (unit * frame.rise))
                            as usize;
                        for horizontal in [0.25, 0.75] {
                            let source_col = (72.0
                                + 2.0 * (column as f32 + horizontal - axis)
                                    / (unit * frame.stretch))
                                .clamp(0.0, 143.0)
                                as usize;
                            total += MARK[source_row * 144 + source_col] as u32;
                        }
                    }
                    let alpha = total / 4;
                    *pixel =
                        alpha << 24 | alpha << 16 | (alpha * 100 / 255) << 8 | (alpha * 57 / 255);
                }
            }
            let label_row = row as i32 - text_top;
            if label_row >= 0 && frame.opacity > 0.0 {
                let start = label_row as usize * self.label.width;
                if let Some(mask) = self.label.alpha.get(start..start + self.label.width) {
                    for (offset, &coverage) in mask.iter().skip(shift).enumerate() {
                        let column = text_left.round() as i32 + offset as i32;
                        if let Some(pixel) = line.get_mut(column as usize) {
                            *pixel = (frame.opacity * coverage as f32) as u32 * 0x01010101;
                        }
                    }
                }
            }
        }
        self.shade(pixels, 1.0, 1.0, 0.73);
        self.shade(pixels, 5.0, 3.0, 0.53);
        Some(if !animate {
            DURATION - elapsed
        } else if (HOLD..EXIT).contains(&elapsed) {
            EXIT - elapsed
        } else {
            16
        })
    }

    fn shade(&mut self, pixels: &mut [u32], blur: f32, offset: f32, opacity: f32) {
        let radius = (blur * self.scale).round() as usize;
        let shift = (offset * self.scale).round() as usize * self.width;
        let height = pixels.len() / self.width;
        for (alpha, pixel) in self.shadow.iter_mut().zip(pixels.iter()) {
            *alpha = (pixel >> 24) as u8;
        }
        blur_transpose(&self.shadow, &mut self.scratch, self.width, radius);
        blur_transpose(&self.scratch, &mut self.shadow, height, radius);
        for (pixel, &alpha) in pixels[shift..].iter_mut().zip(&self.shadow) {
            let extra = (255 - (*pixel >> 24)) * (alpha as f32 * opacity) as u32 / 255;
            *pixel += extra << 24;
        }
    }
}

fn blur_transpose(input: &[u8], output: &mut [u8], width: usize, radius: usize) {
    let height = input.len() / width;
    let diameter = (2 * radius + 1) as u32;
    for (row, line) in input.chunks_exact(width).enumerate() {
        let mut sum: u32 = line[..radius].iter().map(|&value| value as u32).sum();
        for column in 0..width {
            if column + radius < width {
                sum += line[column + radius] as u32;
            }
            if column > radius {
                sum -= line[column - radius - 1] as u32;
            }
            output[column * height + row] = (sum / diameter) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface(scale: f32) -> (Renderer, Vec<u32>) {
        let width = (WIDTH as f32 * scale).round() as usize;
        let height = (HEIGHT as f32 * scale).round() as usize;
        let label_width = (65.0 * scale) as usize;
        let label = Label {
            width: label_width,
            alpha: vec![255; label_width * (14.0 * scale) as usize],
        };
        (
            Renderer::new(width, height, scale, label),
            vec![0; width * height],
        )
    }

    #[test]
    fn bounce_anchors_the_foot_and_reverses_the_top() {
        let landing = Frame::at(264);
        let rebound = Frame::at(365);
        assert_eq!(landing.bend(0.0), 0.0);
        assert_eq!(rebound.bend(0.0), 0.0);
        assert!(landing.bend(1.0) < 0.0 && landing.rise < 1.0);
        assert!(rebound.bend(1.0) > 0.0 && rebound.rise > 1.0);
        assert_eq!(landing.opacity, 0.0);
        assert_eq!(Frame::at(HOLD).opacity, 1.0);
    }

    #[test]
    fn transparent_edges_and_premultiplied_frames_at_multiple_dpis() {
        for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
            let (mut renderer, mut pixels) = surface(scale);
            for elapsed in [0, 113, 213, 264, 365, 420, HOLD, 1840, 1940, 2060, 2160] {
                renderer.paint(&mut pixels, elapsed, true).unwrap();
                assert_eq!(
                    pixels.iter().all(|&pixel| pixel == 0),
                    elapsed == 0 || elapsed == 2160
                );
                assert!(pixels.iter().all(|&pixel| {
                    let [blue, green, red, alpha] = pixel.to_le_bytes();
                    red <= alpha && green <= alpha && blue <= alpha
                }));
                if elapsed == HOLD {
                    assert!(pixels.contains(&0xffff6439));
                    assert!(pixels.contains(&0xffffffff));
                    assert!(
                        pixels
                            .iter()
                            .any(|pixel| *pixel > 0 && *pixel & 0xffffff == 0)
                    );
                    assert_eq!(pixels[renderer.width * 45 + 5], 0);
                }
            }
        }
    }

    #[test]
    fn hold_and_reduced_motion_do_not_poll_at_frame_rate() {
        let (mut renderer, mut pixels) = surface(1.0);
        assert_eq!(renderer.paint(&mut pixels, HOLD, true), Some(EXIT - HOLD));
        let settled = pixels.clone();
        assert_eq!(renderer.paint(&mut pixels, 0, false), Some(DURATION));
        assert_eq!(pixels, settled);
        assert_eq!(renderer.paint(&mut pixels, DURATION, false), None);
        assert_eq!(renderer.paint(&mut pixels, DURATION + 50, true), None);
    }
}
