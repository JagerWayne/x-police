//! Spheres against the static world: axis-aligned boxes, capsules (dome ribs),
//! the street and the dome interior. Boxes are binned into a grid on the ground
//! plane so a query touches only the nearby ones.

use bevy::prelude::*;

pub const DOME_RADIUS: f32 = 460.0;

const CELL: f32 = 8.0;
const ORIGIN: f32 = -480.0;
const SIDE: usize = 120;

#[derive(Clone, Copy, Debug)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn new(center: Vec3, size: Vec3) -> Self {
        Self { min: center - size / 2.0, max: center + size / 2.0 }
    }

    pub fn contains(&self, p: Vec3, pad: f32) -> bool {
        p.cmpge(self.min - pad).all() && p.cmple(self.max + pad).all()
    }
}

/// A round-ended tube, for the dome ribs.
#[derive(Clone, Copy, Debug)]
pub struct Capsule {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
}

impl Capsule {
    fn closest(&self, p: Vec3) -> Vec3 {
        let ab = self.b - self.a;
        let t = ((p - self.a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
        self.a + ab * t
    }
}

#[derive(Resource, Default)]
pub struct Colliders {
    pub boxes: Vec<Aabb>,
    pub capsules: Vec<Capsule>,
    /// Indices into `boxes` per ground cell, row-major. Empty means "scan everything".
    cells: Vec<Vec<u32>>,
}

fn cell_of(v: f32) -> usize {
    ((v - ORIGIN) / CELL).floor().clamp(0.0, (SIDE - 1) as f32) as usize
}

impl Colliders {
    pub fn new(boxes: Vec<Aabb>, capsules: Vec<Capsule>) -> Self {
        let mut cells = vec![Vec::new(); SIDE * SIDE];
        for (i, b) in boxes.iter().enumerate() {
            for x in cell_of(b.min.x)..=cell_of(b.max.x) {
                for z in cell_of(b.min.z)..=cell_of(b.max.z) {
                    cells[x * SIDE + z].push(i as u32);
                }
            }
        }
        Self { boxes, capsules, cells }
    }

    /// Boxes whose ground footprint may touch the rectangle `lo..hi` (XZ used only).
    /// Lazy: nothing is allocated, so per-sphere queries stay cheap.
    fn near(&self, lo: Vec3, hi: Vec3) -> impl Iterator<Item = &Aabb> + '_ {
        (cell_of(lo.x)..=cell_of(hi.x))
            .flat_map(move |x| (cell_of(lo.z)..=cell_of(hi.z)).map(move |z| x * SIDE + z))
            .flat_map(move |cell| self.cells.get(cell).into_iter().flatten())
            .map(move |&i| &self.boxes[i as usize])
    }

    /// Is the point inside solid geometry, below the street or outside the dome?
    pub fn blocked(&self, p: Vec3) -> bool {
        p.y <= 0.0
            || p.length() >= DOME_RADIUS
            || self.near(p, p).any(|b| b.contains(p, 0.0))
            || self.capsules.iter().any(|c| {
                let reach = c.radius;
                let (lo, hi) = (c.a.min(c.b) - reach, c.a.max(c.b) + reach);
                !(p.cmplt(lo).any() || p.cmpgt(hi).any()) && c.closest(p).distance(p) < c.radius
            })
    }

    /// Pushes a sphere out of everything and removes the velocity into each surface,
    /// so it slides. Returns the hardest impact speed.
    pub fn slide(&self, position: &mut Vec3, velocity: &mut Vec3, radius: f32) -> f32 {
        let mut impact = 0.0f32;
        let mut hit = |normal: Vec3, velocity: &mut Vec3| {
            let into = velocity.dot(normal);
            if into < 0.0 {
                impact = impact.max(-into);
                *velocity -= normal * into;
            }
        };
        for b in self.near(*position - radius, *position + radius) {
            if !b.contains(*position, radius) {
                continue;
            }
            let closest = position.clamp(b.min, b.max);
            let away = *position - closest;
            let distance = away.length();
            if distance > 1e-4 {
                if distance < radius {
                    let normal = away / distance;
                    *position = closest + normal * radius;
                    hit(normal, velocity);
                }
                continue;
            }
            // Centre is inside the box: leave through the nearest face.
            let exits = [
                (position.x - b.min.x, Vec3::NEG_X),
                (b.max.x - position.x, Vec3::X),
                (position.y - b.min.y, Vec3::NEG_Y),
                (b.max.y - position.y, Vec3::Y),
                (position.z - b.min.z, Vec3::NEG_Z),
                (b.max.z - position.z, Vec3::Z),
            ];
            let (depth, normal) = exits
                .into_iter()
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .expect("six faces");
            *position += normal * (depth + radius);
            hit(normal, velocity);
        }
        for c in &self.capsules {
            let reach = radius + c.radius;
            let (lo, hi) = (c.a.min(c.b) - reach, c.a.max(c.b) + reach);
            if position.cmplt(lo).any() || position.cmpgt(hi).any() {
                continue;
            }
            let closest = c.closest(*position);
            let away = *position - closest;
            let distance = away.length();
            if distance < reach {
                let normal = if distance > 1e-4 { away / distance } else { Vec3::Y };
                *position = closest + normal * reach;
                hit(normal, velocity);
            }
        }
        if position.y < radius {
            position.y = radius;
            hit(Vec3::Y, velocity);
        }
        let limit = DOME_RADIUS - radius;
        if position.length() > limit {
            let normal = -position.normalize();
            *position = -normal * limit;
            hit(normal, velocity);
        }
        impact
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slides_along_a_wall_instead_of_stopping() {
        let world = Colliders::new(vec![Aabb::new(vec3(10.0, 5.0, 0.0), vec3(4.0, 10.0, 40.0))], vec![]);
        let mut position = vec3(6.0, 5.0, 0.0);
        let mut velocity = vec3(20.0, 0.0, 7.0);
        let impact = world.slide(&mut position, &mut velocity, 3.0);
        assert!((position.x - 5.0).abs() < 1e-4);
        assert_eq!(velocity, vec3(0.0, 0.0, 7.0));
        assert_eq!(impact, 20.0);
    }

    #[test]
    fn ejects_from_inside_and_stays_in_the_dome() {
        let world = Colliders::new(vec![Aabb::new(vec3(0.0, 10.0, 0.0), vec3(10.0, 20.0, 10.0))], vec![]);
        let mut position = vec3(4.0, 10.0, 0.0);
        let mut velocity = Vec3::ZERO;
        world.slide(&mut position, &mut velocity, 2.0);
        assert!(!world.boxes[0].contains(position, 1.9));

        let mut position = vec3(0.0, 1000.0, 0.0);
        world.slide(&mut position, &mut velocity, 2.0);
        assert!(position.length() <= DOME_RADIUS - 2.0 + 1e-3);
    }

    #[test]
    fn grid_finds_boxes_far_from_the_origin_and_capsules_push() {
        let far = Aabb::new(vec3(300.0, 5.0, -200.0), vec3(4.0, 10.0, 4.0));
        let rib = Capsule { a: vec3(-100.0, 50.0, 0.0), b: vec3(100.0, 50.0, 0.0), radius: 5.0 };
        let world = Colliders::new(vec![far], vec![rib]);
        let mut position = vec3(301.5, 5.0, -200.0);
        let mut velocity = Vec3::ZERO;
        world.slide(&mut position, &mut velocity, 1.0);
        assert!((position.x - 303.0).abs() < 1e-4);

        let mut position = vec3(0.0, 52.0, 0.0);
        world.slide(&mut position, &mut velocity, 1.0);
        assert!((position.y - 56.0).abs() < 1e-4);
        assert!(world.blocked(vec3(0.0, 50.0, 0.0)));
    }
}
