//! A tiny software canvas for the radar, gauges, brackets and cockpit screens.
//! Drawing is in logical units; each logical pixel is a `scale` x `scale` block of texels,
//! so thin lines stay crisp when the image is shown at its logical size.

use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};

pub struct Canvas {
    pub image: Handle<Image>,
    width: u32,
    height: u32,
    scale: u32,
    pixels: Vec<u8>,
}

impl Canvas {
    pub fn new(images: &mut Assets<Image>, width: u32, height: u32, scale: u32) -> Self {
        let (w, h) = (width * scale, height * scale);
        let size = Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let image = images.add(Image::new_fill(
            size,
            TextureDimension::D2,
            &[0, 0, 0, 0],
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        ));
        Self { image, width, height, scale, pixels: vec![0; (w * h * 4) as usize] }
    }

    pub fn clear(&mut self) {
        self.pixels.fill(0);
    }

    pub fn upload(&self, images: &mut Assets<Image>) {
        if let Some(mut image) = images.get_mut(&self.image) {
            image.data = Some(self.pixels.clone());
        }
    }

    /// Writes a logical pixel, keeping whichever alpha is stronger.
    pub fn plot(&mut self, x: f32, y: f32, color: [u8; 4]) {
        let (x, y) = (x.round() as i32, y.round() as i32);
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let s = self.scale;
        let row = self.width * s;
        for dy in 0..s {
            for dx in 0..s {
                let (px, py) = (x as u32 * s + dx, y as u32 * s + dy);
                let i = ((py * row + px) * 4) as usize;
                if color[3] >= self.pixels[i + 3] {
                    self.pixels[i..i + 4].copy_from_slice(&color);
                }
            }
        }
    }

    pub fn line(&mut self, a: Vec2, b: Vec2, color: [u8; 4]) {
        // Guard against non-finite or far-off endpoints (e.g. a near-plane projection).
        if !(a.is_finite() && b.is_finite()) || a.distance(b) > 4096.0 {
            return;
        }
        let steps = a.distance(b).ceil().max(1.0) as u32;
        for i in 0..=steps {
            let p = a.lerp(b, i as f32 / steps as f32);
            self.plot(p.x, p.y, color);
        }
    }

    /// Part of an ellipse; angles run clockwise from 3 o'clock.
    pub fn arc(&mut self, centre: Vec2, radii: Vec2, from: f32, to: f32, color: [u8; 4]) {
        let steps = ((to - from).abs() * radii.max_element()).ceil().clamp(1.0, 4096.0) as u32;
        for i in 0..=steps {
            let a = from + (to - from) * i as f32 / steps as f32;
            self.plot(centre.x + a.cos() * radii.x, centre.y + a.sin() * radii.y, color);
        }
    }

    pub fn disc(&mut self, centre: Vec2, radius: f32, color: [u8; 4]) {
        let r = radius.ceil() as i32;
        for y in -r..=r {
            for x in -r..=r {
                if ((x * x + y * y) as f32) <= radius * radius {
                    self.plot(centre.x + x as f32, centre.y + y as f32, color);
                }
            }
        }
    }

    pub fn rect(&mut self, min: Vec2, max: Vec2, color: [u8; 4]) {
        for y in min.y as i32..=max.y as i32 {
            for x in min.x as i32..=max.x as i32 {
                self.plot(x as f32, y as f32, color);
            }
        }
    }

    /// Fills an ellipse pixel by pixel. `shade` gets the position normalised to the unit circle
    /// and returns a colour, or `None` to leave that pixel alone.
    pub fn fill_ellipse(&mut self, centre: Vec2, radii: Vec2, shade: impl Fn(Vec2) -> Option<[u8; 4]>) {
        let (min, max) = ((centre - radii).floor(), (centre + radii).ceil());
        for y in min.y as i32..=max.y as i32 {
            for x in min.x as i32..=max.x as i32 {
                let n = (vec2(x as f32, y as f32) - centre) / radii;
                if n.length_squared() <= 1.0
                    && let Some(color) = shade(n)
                {
                    self.plot(x as f32, y as f32, color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_off_the_edge_is_ignored() {
        let mut images = Assets::<Image>::default();
        let mut canvas = Canvas::new(&mut images, 8, 8, 1);
        canvas.line(vec2(-20.0, -20.0), vec2(20.0, 20.0), [255; 4]);
        assert_eq!(canvas.pixels[..4], [255; 4]);
    }

    #[test]
    fn ellipse_fill_stays_inside_its_outline() {
        let mut images = Assets::<Image>::default();
        let mut canvas = Canvas::new(&mut images, 8, 8, 1);
        canvas.fill_ellipse(vec2(4.0, 4.0), vec2(3.0, 3.0), |_| Some([255; 4]));
        let at = |x: usize, y: usize| (y * 8 + x) * 4;
        assert_eq!(canvas.pixels[at(4, 4)..at(4, 4) + 4], [255; 4]);
        assert_eq!(canvas.pixels[at(0, 0) + 3], 0);
    }
}
