//! Clipper's closed-path union for SVG fills.
use super::{Diagnostic, Result};
use clipper2_rust::{ClipType, Clipper64, ClipperBase, FillRule, Paths64, PolyTree64};

pub(super) fn union(paths: &Paths64, rule: FillRule) -> Result<PolyTree64> {
    let mut engine = Clipper64::new();
    engine.add_subject(paths);
    let mut tree = PolyTree64::new();
    // Small fills have little repeated ring traversal to amortize repacking.
    let large = paths.len() >= 64 && paths.iter().map(Vec::len).sum::<usize>() >= 32_768;
    let success = if large {
        union_packed(&mut engine.base, rule, &mut tree)
    } else {
        engine.execute_tree(ClipType::Union, rule, &mut tree, &mut vec![])
    };
    if !success || engine.error_code() != 0 {
        return Err(Diagnostic::new(
            "SVG_FILL_FAILED",
            "could not resolve SVG filled contours",
        ));
    }
    Ok(tree)
}

fn union_packed(base: &mut ClipperBase, rule: FillRule, tree: &mut PolyTree64) -> bool {
    if !base.execute_internal(ClipType::Union, rule, true) {
        return false;
    }
    pack_output_rings(base);
    // The closed-path branch of Clipper64::build_tree64. check_bounds may
    // split a ring and append another output record during this traversal.
    let mut i = 0;
    while i < base.outrec_list.len() {
        if base.check_bounds(i) {
            base.recursive_check_owners(i, tree);
        }
        i += 1;
    }
    base.succeeded
}

fn pack_output_rings(base: &mut ClipperBase) {
    // The completed sweep allocated points in scanline order. Clipper now
    // walks each enclosing ring for many holes. Store its linked points
    // together while retaining each record's start, links and traversal order.
    // Only the live rings are used by the subsequent tree construction.
    let old = &base.outpt_arena;
    let mut new_index = vec![usize::MAX; old.len()];
    let mut packed = Vec::with_capacity(old.len());
    for record in &mut base.outrec_list {
        if let Some(start) = record.pts {
            let mut i = start;
            while new_index[i] == usize::MAX {
                new_index[i] = packed.len();
                packed.push(old[i].clone());
                i = old[i].next;
            }
            record.pts = Some(new_index[start]);
        }
    }
    for point in &mut packed {
        point.prev = new_index[point.prev];
        point.next = new_index[point.next];
    }
    base.outpt_arena = packed;
}

#[cfg(test)]
mod tests {
    use super::*;
    use clipper2_rust::make_path64;

    #[test]
    fn packing_preserves_every_tree_node_and_vertex_for_both_fill_rules() {
        let paths = vec![
            make_path64(&[0, 0, 80, 0, 80, 80, 0, 80]),
            make_path64(&[10, 10, 10, 70, 70, 70, 70, 10]),
            make_path64(&[20, 20, 60, 20, 60, 60, 20, 60]),
            // A self-crossing ring and two overlapping rings with horizontal edges.
            make_path64(&[90, 0, 150, 70, 90, 70, 150, 0]),
            make_path64(&[100, 15, 140, 15, 140, 45, 100, 45]),
            make_path64(&[130, 15, 160, 15, 160, 45, 130, 45]),
        ];
        for rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let mut reference = Clipper64::new();
            reference.add_subject(&paths);
            let mut expected = PolyTree64::new();
            assert!(reference.execute_tree(ClipType::Union, rule, &mut expected, &mut vec![]));

            let mut packed = Clipper64::new();
            packed.add_subject(&paths);
            let mut actual = PolyTree64::new();
            assert!(union_packed(&mut packed.base, rule, &mut actual));
            assert_eq!(actual.nodes.len(), expected.nodes.len());
            for (a, b) in actual.nodes.iter().zip(&expected.nodes) {
                assert_eq!(a.parent(), b.parent());
                assert_eq!(a.children(), b.children());
                assert_eq!(a.polygon(), b.polygon());
            }
        }
    }
}
