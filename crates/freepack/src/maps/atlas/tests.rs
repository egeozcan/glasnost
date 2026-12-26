//! Design checks for the twenty maps, in addition to the pack's import tests.
use super::{Cell, Design, Field, foundation, square};
use crate::maps::MAPS;

fn atlas() -> impl Iterator<Item = Field> {
    MAPS.iter().filter_map(|p| {
        let Design::Atlas(chart) = p.design else {
            return None;
        };
        let field = p.field();
        assert_eq!(field.starts.len(), chart.seats, "{}", p.name);
        Some(field)
    })
}

// spec: S-0009 claim 4, with the LocalSize written by Field::text.
// Exclude the outermost levels as well so paths stay inside the camera.
fn playable(f: &Field, (x, y): Cell) -> bool {
    let (w, h) = f.plan.size;
    x + y > w + 8 + 3 && x + y <= w + 2 * h - 10 && (x - y).abs() < w - 4
}

#[test]
fn home_fields_and_footprints() {
    for f in atlas() {
        let name = f.plan.name;
        let mut occupied = vec![false; f.wet.len()];
        let mut mark = |x, y| {
            assert!(
                playable(&f, (x, y)) && f.open(x, y),
                "{name}: bad site {x},{y}"
            );
            assert!(
                !std::mem::replace(&mut occupied[f.at(x, y)], true),
                "{name}: overlap at {x},{y}"
            );
        };
        for &(x, y, id) in &f.houses {
            let (w, h) = foundation(id);
            for i in 0..w {
                for j in 0..h {
                    mark(x + i, y + j);
                }
            }
        }
        for &(x, y) in &f.lodes {
            mark(x, y);
        }
        for &(x, y, _, _) in &f.ore {
            mark(x, y);
        }
        for &(x, y, _) in &f.objects {
            assert!(!occupied[f.at(x, y)], "{name}: tree or rock on a lot");
            occupied[f.at(x, y)] = true;
        }
        for &(x, y) in &f.starts {
            let distance = |(a, b): Cell| (x - a).pow(2) + (y - b).pow(2);
            assert!(
                f.starts
                    .iter()
                    .all(|&s| s == (x, y) || distance(s) >= 40 * 40),
                "{name}: close starts"
            );
            for (i, j) in square(7).filter(|(i, j)| i * i + j * j <= 49) {
                let c = (x + i, y + j);
                assert!(
                    f.open(c.0, c.1) && playable(&f, c) && !occupied[f.at(c.0, c.1)],
                    "{name}: blocked base at {c:?}"
                );
            }
            assert_eq!(
                f.lodes.iter().map(|&s| distance(s)).min(),
                Some(145),
                "{name}"
            );
            assert!(
                f.ore
                    .iter()
                    .all(|&(a, b, k, _)| k >= 102 || distance((a, b)) > 18 * 18),
                "{name}: home gems"
            );
        }
        assert_eq!(f.riches(18), vec![352; f.starts.len()], "{name}");
    }
}

// Conservative land access: avoid even partial shore tiles and all
// buildings, trees and lodes. Only step across shared edges.
fn reachable(f: &Field, margin: i32) -> Vec<bool> {
    let mut free = vec![false; f.wet.len()];
    for y in 1..f.side - 1 {
        for x in 1..f.side - 1 {
            free[f.at(x, y)] = playable(f, (x, y)) && f.corners(x, y).iter().all(|&i| !f.wet[i]);
        }
    }
    for &(x, y, _) in &f.objects {
        free[f.at(x, y)] = false;
    }
    for &(x, y) in &f.lodes {
        free[f.at(x, y)] = false;
    }
    for &(x, y, id) in &f.houses {
        let (w, h) = foundation(id);
        for i in 0..w {
            for j in 0..h {
                free[f.at(x + i, y + j)] = false;
            }
        }
    }
    let mut seen = vec![false; f.wet.len()];
    let mut stack = vec![f.starts[0]];
    while let Some((x, y)) = stack.pop() {
        let i = f.at(x, y);
        if seen[i] || !free[i] || square(margin).any(|(a, b)| !free[f.at(x + a, y + b)]) {
            continue;
        }
        seen[i] = true;
        stack.extend([(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]);
    }
    seen
}

#[test]
fn connected_bases_and_accessible_objectives() {
    for f in atlas() {
        let name = f.plan.name;
        let wide = reachable(&f, 1);
        for &(x, y) in &f.starts {
            assert!(wide[f.at(x, y)], "{name}: no three-cell route to {x},{y}");
        }
        let land = reachable(&f, 0);
        for &(x, y, _, _) in &f.ore {
            assert!(
                land[f.at(x, y)],
                "{name}: unreachable ore or gems at {x},{y}"
            );
        }
        for &(x, y, id) in &f.houses {
            let (w, h) = foundation(id);
            assert!(
                (-1..=w).any(|a| (-1..=h).any(|b| land[f.at(x + a, y + b)])),
                "{name}: unreachable {id} at {x},{y}"
            );
        }
    }
}
