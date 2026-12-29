//! Which copper layers a via or a pad is on, if it only is on those that use it.
//!
//! KiCad 7, 9 and 10 go by this: it is on the layers that it shares with a track, a via or a pad
//! that it touches, and on those where its fill of a zone is saved to reach it. Where it has no
//! copper by itself only its hole counts.
//!
//! Tracks and vias take over the net of a pad that they touch, whatever the file says, so nets only
//! matter for pads: two of them connect if they have the same net, and one without a net only
//! connects to what has none either.

type P = (f64, f64);

/// All points that are nearer than `round` to a point, a path or an area.
#[derive(Clone, Debug)]
pub(crate) struct Shape {
    pub points: Vec<P>,
    pub is_area: bool,
    pub round: f64,
}

/// A track, a via or a pad.
#[derive(Clone, Debug)]
pub(crate) struct Joint {
    /// One bit for each copper layer that it can be on, from the front.
    pub on: u64,
    /// Those on which it has copper whatever touches it.
    pub always: u64,
    pub copper: Vec<Shape>,
    pub hole: Option<Shape>,
    pub is_pad: bool,
    /// The number or name of its net as in the file, and empty if it has none.
    pub net: String,
}

impl Shape {
    fn sides(&self) -> impl Iterator<Item = (P, P)> + '_ {
        let n = self.points.len();
        let count = match (n, self.is_area) {
            (1, _) => 1,
            (_, true) => n,
            _ => n - 1,
        };
        (0..count).map(move |k| (self.points[k], self.points[(k + 1) % n]))
    }

    /// Left, bottom, right and top.
    fn around(&self) -> [f64; 4] {
        let far = f64::INFINITY;
        self.points.iter().fold([far, far, -far, -far], |b, p| {
            [
                b[0].min(p.0 - self.round),
                b[1].min(p.1 - self.round),
                b[2].max(p.0 + self.round),
                b[3].max(p.1 + self.round),
            ]
        })
    }

    fn holds(&self, (x, y): P) -> bool {
        self.is_area
            && self.sides().fold(false, |is_in, ((ax, ay), (bx, by))| {
                let crosses = (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax;
                is_in != crosses
            })
    }

    fn touches(&self, other: &Self) -> bool {
        if self.points.is_empty() || other.points.is_empty() {
            return false;
        }
        let reach = self.round + other.round;
        self.holds(other.points[0])
            || other.holds(self.points[0])
            || self
                .sides()
                .any(|a| other.sides().any(|b| apart(a, b) < reach))
    }
}

/// The least distance of two lines.
fn apart((a, b): (P, P), (c, d): (P, P)) -> f64 {
    let turn = |a: P, b: P, c: P| (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    if turn(a, b, c) * turn(a, b, d) < 0.0 && turn(c, d, a) * turn(c, d, b) < 0.0 {
        // Less than the reach of two areas, which is nothing.
        return -1.0;
    }
    let to_line = |p: P, a: P, b: P| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let long = dx * dx + dy * dy;
        let at = match long > 0.0 {
            true => (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / long).clamp(0.0, 1.0),
            false => 0.0,
        };
        (p.0 - a.0 - at * dx).hypot(p.1 - a.1 - at * dy)
    };
    to_line(a, c, d)
        .min(to_line(b, c, d))
        .min(to_line(c, a, b))
        .min(to_line(d, a, b))
}

impl Joint {
    fn on_layer(&self, is_copper: bool) -> &[Shape] {
        match is_copper {
            true => &self.copper,
            false => self.hole.as_slice(),
        }
    }

    /// How much there is to look at, with the hole. Never nothing.
    fn sides(&self) -> usize {
        let all = self.copper.iter().chain(&self.hole);
        1 + all.map(|s| s.points.len()).sum::<usize>()
    }

    fn around(&self) -> [f64; 4] {
        let far = f64::INFINITY;
        let all = self.copper.iter().chain(&self.hole).map(Shape::around);
        all.fold([far, far, -far, -far], |a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })
    }

    /// Whether the two meet on a layer that both are on.
    fn meets(&self, other: &Self) -> bool {
        let is_open = |a: &Self, b: &Self| a.is_pad && a.net.is_empty() && !b.net.is_empty();
        let other_net = self.is_pad && other.is_pad && self.net != other.net;
        if other_net || is_open(self, other) || is_open(other, self) {
            return false;
        }
        let both = self.on & other.on;
        [(true, true), (true, false), (false, true), (false, false)]
            .into_iter()
            .any(|(own, theirs)| {
                let mine = if own { self.always } else { !self.always };
                let others = if theirs { other.always } else { !other.always };
                both & mine & others != 0
                    && self
                        .on_layer(own)
                        .iter()
                        .any(|a| other.on_layer(theirs).iter().any(|b| a.touches(b)))
            })
    }
}

/// The layers of each joint, without those that nothing uses. `None` if that takes more than
/// `looks`.
pub(crate) fn used(joints: &[Joint], looks: &mut u64) -> Option<Vec<u64>> {
    let mut out: Vec<u64> = joints.iter().map(|j| j.always & j.on).collect();
    let boxes: Vec<[f64; 4]> = joints.iter().map(Joint::around).collect();
    let mut asked: Vec<usize> = (0..joints.len())
        .filter(|n| joints[*n].on & !joints[*n].always != 0)
        .collect();
    asked.sort_by(|a, b| boxes[*a][0].total_cmp(&boxes[*b][0]));
    let widest = asked.iter().map(|n| boxes[*n][2] - boxes[*n][0]);
    let widest = widest.fold(0.0, f64::max);
    for (m, other) in joints.iter().enumerate() {
        let near = boxes[m];
        let first = asked.partition_point(|n| boxes[*n][0] < near[0] - widest);
        for n in &asked[first..] {
            let own = boxes[*n];
            if own[0] > near[2] {
                break;
            }
            *looks = looks.checked_sub(1)?;
            let is_far = own[2] < near[0] || own[3] < near[1] || own[1] > near[3];
            if *n == m || is_far {
                continue;
            }
            *looks = looks.checked_sub(joints[*n].sides() as u64 * other.sides() as u64)?;
            if joints[*n].meets(other) {
                out[*n] |= joints[*n].on & other.on;
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Also a pad without copper costs something, as its hole is compared.
    #[test]
    fn looking_at_holes_is_not_free() {
        let hole = Shape {
            points: vec![(0.0, 0.0)],
            is_area: false,
            round: 1.0,
        };
        let bare = Joint {
            on: 1,
            always: 0,
            copper: Vec::new(),
            hole: Some(hole),
            is_pad: true,
            net: String::new(),
        };
        let far = |n: u32| (100.0 * f64::from(n).cos(), 100.0 * f64::from(n).sin());
        let large = Joint {
            on: 1,
            always: 1,
            copper: vec![Shape {
                points: (0..10_000).map(far).collect(),
                is_area: false,
                round: 1.0,
            }],
            hole: None,
            is_pad: false,
            net: String::new(),
        };
        let mut joints = vec![bare; 100];
        joints.push(large);
        assert!(used(&joints, &mut 1_000_000).is_none());
        let mut looks = 10_000_000;
        assert_eq!(used(&joints, &mut looks).map(|u| u.len()), Some(101));
        assert!(looks < 9_000_000, "{looks}");
    }
}
