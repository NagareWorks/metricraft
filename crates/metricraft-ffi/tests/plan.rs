use metricraft_ffi::{
    editing::{mc_expr_at_path, mc_expr_shares_node, McBuildOptions},
    expression::mc_expr_free,
    mc_error_free, mc_last_error, mc_string_free,
    plan::{mc_expr_compile, mc_expr_find, McStep},
};
use std::{
    ffi::CStr,
    ptr::{null, null_mut},
};

const LEAF: McStep = McStep {
    op_len: 6,
    a_len: 2,
    b_len: 0,
    children: 0,
};
const ADD: McStep = McStep {
    op_len: 1,
    a_len: 0,
    b_len: 0,
    children: 2,
};

#[test]
fn one_plan_shares_references_and_searches_occurrences() {
    unsafe {
        let mut text = null_mut();
        let root = mc_expr_compile(
            [LEAF, ADD].as_ptr(),
            2,
            b"metricup+".as_ptr(),
            9,
            [0, 0].as_ptr(),
            2,
            0,
            null(),
            &mut text,
        );
        assert!(!root.is_null());
        assert_eq!(CStr::from_ptr(text).to_bytes(), b"(up + up)");
        mc_string_free(text);
        let a = mc_expr_at_path(root, [0].as_ptr(), 1);
        let b = mc_expr_at_path(root, [1].as_ptr(), 1);
        assert_eq!(mc_expr_shares_node(a, b), 1);
        mc_expr_free(a);
        mc_expr_free(b);
        let paths = mc_expr_find(root, null(), null(), c"up".as_ptr(), null(), 0, 0, 0, 0);
        assert_eq!(CStr::from_ptr(paths).to_bytes(), b"[[0],[1]]");
        mc_string_free(paths);
        let paths = mc_expr_find(root, null(), null(), null(), null(), 0, 2, 0, 0);
        assert_eq!(CStr::from_ptr(paths).to_bytes(), b"[[]]");
        mc_string_free(paths);
        for (depth, op, work, count) in [(1, 0, 0, 0), (0, 3, 0, 0), (0, 0, 1, 0), (0, 0, 0, 1)] {
            assert!(
                mc_expr_find(root, null(), null(), null(), null(), depth, op, work, count)
                    .is_null()
            );
            let err = mc_last_error();
            assert!(!err.is_null());
            mc_error_free(err);
        }
        mc_expr_free(root);
    }
}

#[test]
fn reject_incomplete_invalid_and_oversized_plans() {
    unsafe {
        let data = b"metricup+";
        for (len, refs) in [
            (9, &[0, 1][..]),
            (9, &[0][..]),
            (8, &[0, 0][..]),
            (9, &[0, 0, 1][..]),
        ] {
            let mut text = std::ptr::dangling_mut();
            assert!(mc_expr_compile(
                [LEAF, ADD].as_ptr(),
                2,
                data.as_ptr(),
                len,
                refs.as_ptr(),
                refs.len(),
                0,
                null(),
                &mut text
            )
            .is_null());
            assert!(text.is_null());
        }
        for (count, size, n) in [
            (1, 0, 0),
            (0, 1, 0),
            (0, 0, 1),
            (usize::MAX, 0, 0),
            (0, usize::MAX, 0),
            (0, 0, usize::MAX),
        ] {
            assert!(mc_expr_compile(
                null(),
                count,
                null(),
                size,
                null(),
                n,
                0,
                null(),
                null_mut()
            )
            .is_null());
        }
        let limit = McBuildOptions {
            max_output_bytes: 1,
            ..Default::default()
        };
        assert!(
            mc_expr_compile(&LEAF, 1, data.as_ptr(), 8, null(), 0, 0, &limit, null_mut()).is_null()
        );
        assert!(mc_expr_compile(
            &LEAF,
            1,
            b"metricu\xff".as_ptr(),
            8,
            null(),
            0,
            0,
            null(),
            null_mut()
        )
        .is_null());
        assert!(
            mc_expr_compile(&LEAF, 1, data.as_ptr(), 8, null(), 0, 2, null(), null_mut()).is_null()
        );
        let root = mc_expr_compile(&LEAF, 1, data.as_ptr(), 8, null(), 0, 0, null(), null_mut());
        assert!(!root.is_null());
        mc_expr_free(root);
    }
}
