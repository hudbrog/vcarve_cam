use super::{Contour, PlotSettingsV5, Point, Result, stroke_ends};
use crate::geometry::Segment;

pub(super) struct Stroke {
    pub source: Vec<Point>,
    pub kept: Vec<usize>,
    pub budget: f64,
}

/// Match source vertices to successive positions on the chord. Linear
/// interpolation between matches bounds the whole stroke in drawing order,
/// including a path that doubles back along the same line.
fn deviations(
    source: &[Point],
    start: Point,
    end: Point,
) -> impl Iterator<Item = (usize, f64)> + '_ {
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let length2 = dx * dx + dy * dy;
    let mut progress = 0.0_f64;
    source[1..source.len() - 1]
        .iter()
        .enumerate()
        .map(move |(i, &p)| {
            if length2 > 0. {
                let t = ((p.x - start.x) * dx + (p.y - start.y) * dy) / length2;
                progress = progress.max(t.min(1.));
            }
            (i + 1, p.distance(start.lerp(end, progress)))
        })
}

pub(super) fn worst_deviation(source: &[Point], start: Point, end: Point) -> (usize, f64) {
    deviations(source, start, end).fold(
        (0, 0.),
        |worst, point| if point.1 > worst.1 { point } else { worst },
    )
}

impl Stroke {
    pub(super) fn new(
        chain: &Contour,
        settings: &PlotSettingsV5,
        tolerance: Option<f64>,
    ) -> Result<Self> {
        let first = chain.vertices[0];
        let mut source: Vec<_> = std::iter::once(first)
            .chain(stroke_ends(chain, settings.closure_gap_mm)?)
            .collect();
        source.dedup();
        // Leave the other half of the job tolerance for coordinate output.
        let budget = tolerance.unwrap_or(0.) * 0.5;
        let target = settings.preferred_move_mm;
        let last = source.len() - 1;
        if target <= 0. || budget <= 0. || last <= 1 {
            return Ok(Self {
                kept: (0..=last).collect(),
                source,
                budget,
            });
        }
        let mut anchors = vec![0];
        for (i, triple) in source.windows(3).enumerate() {
            if triple[0].distance(triple[1]) >= target && triple[1].distance(triple[2]) >= target {
                anchors.push(i + 1);
            }
        }
        anchors.push(last);
        let ring = (chain.closed || chain.vertices.last() == Some(&first)) && last >= 3;
        // Keep a known feasible route through the extent of even a tiny loop.
        // Other choices of vertices can preserve the outline with fewer short moves.
        let mut ring_anchors = anchors.clone();
        if ring {
            let far = (1..=last)
                .max_by(|&a, &b| {
                    first
                        .distance(source[a])
                        .total_cmp(&first.distance(source[b]))
                })
                .unwrap();
            ring_anchors.push(far);
            let diameter = Segment {
                start: first,
                end: source[far],
            };
            if let Some(third) = (1..last)
                .filter(|&i| source[i] != first && source[i] != source[far])
                .max_by(|&a, &b| {
                    diameter
                        .distance(source[a])
                        .total_cmp(&diameter.distance(source[b]))
                })
            {
                ring_anchors.push(third);
            }
            ring_anchors.sort_unstable();
            ring_anchors.dedup();
        }
        let baseline = split_chords(&source, &ring_anchors, budget);
        let mut kept = prefer_long_moves(&source, &anchors, &baseline, target, budget);
        if ring && loses_outline(&source, &kept) {
            kept = prefer_long_moves(&source, &ring_anchors, &baseline, target, budget);
            if loses_outline(&source, &kept) {
                kept = (0..=last).collect();
            }
        }
        Ok(Self {
            source,
            kept,
            budget,
        })
    }
}

/// The tolerance-bounded split also supplies long, verified chords across
/// arbitrarily dense runs that exceed the local search window.
fn split_chords(source: &[Point], anchors: &[usize], budget: f64) -> Vec<usize> {
    let mut keep = vec![false; source.len()];
    for &i in anchors {
        keep[i] = true;
    }
    let mut pending: Vec<_> = anchors.windows(2).map(|s| (s[0], s[1])).collect();
    while let Some((a, b)) = pending.pop() {
        if b <= a + 1 {
            continue;
        }
        let (index, error) = worst_deviation(&source[a..=b], source[a], source[b]);
        if error <= budget && source[a] != source[b] {
            continue;
        }
        // A persistently off-centre split on a long stroke would scan a
        // quadratic number of vertices. A balanced split is conservative.
        let len = b - a;
        let split = if index == 0 || (len > 64 && index.min(len - index) < len / 8) {
            a + len / 2
        } else {
            a + index
        };
        keep[split] = true;
        pending.extend([(a, split), (split, b)]);
    }
    (0..source.len()).filter(|&i| keep[i]).collect()
}

/// Choose a route through the source vertices in order. Minimize moves below
/// the preferred length first, then total moves. Every candidate chord is
/// checked against its entire source span. The split route always participates,
/// so bounding the search on dense inputs cannot worsen its score.
fn prefer_long_moves(
    source: &[Point],
    anchors: &[usize],
    baseline: &[usize],
    target: f64,
    budget: f64,
) -> Vec<usize> {
    const LOOKAHEAD: usize = 32;
    let mut cost = vec![(usize::MAX, usize::MAX); source.len()];
    let mut previous = vec![0; source.len()];
    cost[0] = (0, 0);
    let mut split_edges = baseline.windows(2).peekable();
    for span in anchors.windows(2) {
        if split_edges.peek().is_some_and(|edge| *edge == span)
            && source[span[0]].distance(source[span[1]]) >= target
        {
            // This entire run already costs zero short moves and one draw.
            split_edges.next();
            cost[span[1]] = (cost[span[0]].0, cost[span[0]].1 + 1);
            previous[span[1]] = span[0];
            continue;
        }
        for start in span[0]..span[1] {
            let known = split_edges
                .next_if(|edge| edge[0] == start)
                .map(|edge| edge[1]);
            let stop = span[1].min(start + LOOKAHEAD);
            for end in (start + 1..=stop).chain(known.filter(|&i| i > stop)) {
                let a = source[start];
                let b = source[end];
                if a == b {
                    continue;
                }
                let next = (
                    cost[start].0 + usize::from(a.distance(b) < target),
                    cost[start].1 + 1,
                );
                if next < cost[end]
                    && (known == Some(end)
                        || deviations(&source[start..=end], a, b).all(|(_, d)| d <= budget))
                {
                    cost[end] = next;
                    previous[end] = start;
                }
            }
        }
    }
    let mut end = source.len() - 1;
    let mut kept = vec![end];
    while end > 0 {
        end = previous[end];
        kept.push(end);
    }
    kept.reverse();
    kept
}

fn loses_outline(source: &[Point], kept: &[usize]) -> bool {
    let first = source[0];
    let Some(second) = kept.iter().map(|&i| source[i]).find(|&p| p != first) else {
        return true;
    };
    if !kept
        .iter()
        .any(|&i| source[i] != first && source[i] != second)
    {
        return true;
    }
    // Signed area about the seam avoids cancellation from a large work offset.
    let cross =
        |a: Point, b: Point| (a.x - first.x) * (b.y - first.y) - (a.y - first.y) * (b.x - first.x);
    let original: f64 = source.windows(2).map(|w| cross(w[0], w[1])).sum();
    let simplified: f64 = kept
        .windows(2)
        .map(|w| cross(source[w[0]], source[w[1]]))
        .sum();
    (original > 0. && simplified <= 0.) || (original < 0. && simplified >= 0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dense_path_can_keep_long_chords_beyond_the_search_window() {
        let mut source: Vec<_> = (0..=1000)
            .map(|i| Point::new(i as f64 / 1000., 0.))
            .collect();
        source.extend((1..=1000).map(|i| Point::new(1., i as f64 / 1000.)));
        let anchors = [0, 2000];
        let baseline = split_chords(&source, &anchors, 0.005);
        assert_eq!(
            prefer_long_moves(&source, &anchors, &baseline, 0.1, 0.005),
            [0, 1000, 2000]
        );
    }
}
