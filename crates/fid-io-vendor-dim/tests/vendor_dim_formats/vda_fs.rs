use crate::{failure, geometry, hostile, key, over_budget, M, MM};
use fid_io_vendor_dim::GeomShape;

/// Lays statement lines out in 80 columns with a sequence number in the last eight.
fn numbered(lines: &[String]) -> String {
    lines.iter().enumerate().map(|(i, l)| format!("{l:<72}{:08}\n", (i + 1) * 10)).collect()
}

fn file(body: &str) -> String {
    let mut lines = vec!["PART = HEADER / 20".to_string(), "VDAFS VERSION : 2.0".to_string()];
    lines.extend((0..19).map(|i| format!("TEXT = {i}")));
    lines.extend(body.lines().map(str::to_string));
    lines.push("PART = END".to_string());
    numbered(&lines)
}

fn one(body: &str) -> GeomShape {
    let mut g = geometry(&file(body), "a.vda", M);
    assert_eq!(g.entities.len(), 1, "{:?} {:?}", g.skipped, g.notes);
    g.entities.remove(0).shape
}

#[test]
fn points_point_sets_and_vectors() {
    let g = geometry(
        &file(
            "$$ remark = with / signs\nP001=POINT/21.5,-34.,46.25\nS1 = BEGINSET\n\
             PF001=PSET/2,7.,8.,9.,\n3.5,0.75,11.\nS1 = ENDSET\n\
             DI1=MDI/2,6.,4.,2.,0.,0.,1.,3.5,.25,8.,.6,.8,0.",
        ),
        "a.vda",
        MM,
    );
    assert_eq!(g.entities[0].name, Some(key("P001")));
    assert_eq!((g.entities[0].group.clone(), g.entities[1].group.clone()), (None, Some(key("S1"))));
    assert_eq!(g.entities[0].shape, GeomShape::Point([0.0215, -0.034, 0.04625]));
    assert_eq!(g.entities[1].shape, GeomShape::PointSequence(vec![[0.007, 0.008, 0.009], [0.0035, 0.00075, 0.011]]));
    let GeomShape::PointVectorSequence(v) = &g.entities[2].shape else { panic!() };
    // The direction keeps the file's numbers.
    assert_eq!(v[1], ([0.0035, 0.00025, 0.008], [0.6, 0.8, 0.0]));
    assert_eq!(g.metadata.get("name"), Some(&key("PART")));
}

#[test]
fn a_circle_is_counted_because_its_axes_are_not_documented() {
    let g = geometry(&file("C1 = CIRCLE / 4.,5.,6.,2.,0.,1.,0.,0.,0.,1.,20.,75.\nP = POINT / 1.,2.,3."), "a.vda", M);
    assert_eq!(g.entities.len(), 1);
    assert_eq!(g.skipped.get(&key("CIRCLE")), Some(&1));
    assert_eq!(g.notes.get("circle_axes_not_documented"), Some(&1));
}

#[test]
fn curve_coefficients_are_all_x_then_y_then_z() {
    let shape = one("C = CURVE / 2, 0., 1., 3.,\n2, 1., 2., 3., 4., 5., 6.,\n1, 7., 8., 9.");
    let GeomShape::PolynomialCurve { params, segments } = shape else { panic!() };
    assert_eq!(params, [0.0, 1.0, 3.0]);
    assert_eq!(segments[0].coefficients_m, [[1.0, 3.0, 5.0], [2.0, 4.0, 6.0]]);
    assert_eq!(segments[1].coefficients_m, [[7.0, 8.0, 9.0]]);
}

#[test]
fn surface_coefficients_run_over_the_first_parameter_first() {
    // x = 1 + 2u + 3v + 4uv
    let shape = one("S = SURF / 1,1, 0.,1., 0.,1., 2,2, 1.,2.,3.,4., 0.,0.,1.,0., 0.,0.,0.,0.");
    let GeomShape::PolynomialSurface { patches, .. } = shape else { panic!() };
    assert_eq!((patches[0].order_u, patches[0].order_v), (2, 2));
    assert_eq!(patches[0].coefficients_m, [[1.0, 0.0, 0.0], [2.0, 0.0, 0.0], [3.0, 1.0, 0.0], [4.0, 0.0, 0.0]]);
}

/// The plane patch from (i, 10 j) to (i + 1, 10 j + 10).
fn patch(i: u32, j: u32) -> String {
    format!(",\n2,2, {i}.,1.,0.,0., {}.,0.,10.,0., 0.,0.,0.,0.", 10 * j)
}

#[test]
fn patches_are_put_in_the_order_in_which_they_meet() {
    let head = "S = SURF / 2,2, 0.,1.,2., 0.,1.,2.";
    let first = one(&format!("{head}{}{}{}{}", patch(0, 0), patch(1, 0), patch(0, 1), patch(1, 1)));
    let second = one(&format!("{head}{}{}{}{}", patch(0, 0), patch(0, 1), patch(1, 0), patch(1, 1)));
    assert_eq!(first, second);
    let notes = |order: [String; 4]| geometry(&file(&format!("{head}{}", order.concat())), "a.vda", M).notes;
    assert!(notes([patch(0, 0), patch(1, 0), patch(0, 1), patch(1, 1)]).is_empty());
    let turned = notes([patch(0, 0), patch(0, 1), patch(1, 0), patch(1, 1)]);
    assert_eq!(turned.get("surface_patches_reordered"), Some(&1));
    let GeomShape::PolynomialSurface { patches, .. } = &first else { panic!() };
    assert_eq!(
        patches.iter().map(|p| p.coefficients_m[0]).collect::<Vec<_>>(),
        [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 10.0, 0.0], [1.0, 10.0, 0.0]]
    );
    // Patches that meet in neither order are not guessed.
    let torn = file(&format!("{head}{}{}{}{}", patch(0, 0), patch(5, 7), patch(9, 1), patch(1, 1)));
    let g = geometry(&torn, "a.vda", M);
    assert_eq!((g.entities.len(), g.notes.get("surface_patch_order_unclear")), (0, Some(&1)));
}

#[test]
fn other_elements_are_counted() {
    let g = geometry(
        &file(
            "K = CONS / S,C,0.,1.,1,0.,1.,1,0.,0.\nF = FACE / S,1,1,K,0.,1.\nT = TOP / 1,F,1,K,0.,1.,F,1,K,0.,1.,0\n\
             G = GROUP / 2, F,\nT\nM = TMAT / 1.,0.,0.,0.,1.,0.,0.,0.,1.,0.,0.,0.\nL = TLIST / M,1,F\nN = NOVEL",
        ),
        "a.vda",
        M,
    );
    let names: Vec<String> = g.skipped.keys().map(|k| k.as_display().to_string()).collect();
    assert_eq!(names, ["CONS", "FACE", "GROUP", "NOVEL", "TLIST", "TMAT", "TOP"]);
    assert_eq!(g.notes.get("transformation_list_not_applied"), Some(&1));
}

#[test]
fn bad_files_fail() {
    for (body, reason) in [
        ("P = POINT / 1.,2.", "vda_missing_parameter"),
        ("P = POINT / 1.,2.,3.,4.", "vda_expected_element_name"),
        ("P = POINT / 1.,2.,3", "vda_real_without_point"),
        ("P = POINT / NaN.,2.,3.", "vda_bad_real"),
        ("P = POINT / 1.e999,2.,3.", "vda_bad_real"),
        ("P = PSET / 4294967295,1.,2.,3.", "limit_exceeded"),
        ("P = PSET / 4294967296,1.,2.,3.", "vda_bad_count"),
        ("P = PSET / 2,1.,2.,3.", "vda_missing_parameter"),
        ("C = CURVE / 0,0.", "vda_bad_count"),
        ("C = CURVE / 1,1.,1.,1,0.,0.,0.", "vda_parameter_values_not_increasing"),
        ("S = SURF / 1,1,0.,1.,0.,1.,65535,65535,0.", "limit_exceeded"),
        ("lower = POINT / 1.,2.,3.", "vda_expected_element_name"),
        ("TOOLONGNAME = POINT / 1.,2.,3.", "vda_expected_element_name"),
        ("A = BEGINSET\nB = BEGINSET", "vda_nested_set"),
        ("A = BEGINSET\nB = ENDSET", "vda_end_name_differs"),
        ("A = BEGINSET", "vda_set_not_ended"),
        ("X = END", "vda_end_name_differs"),
        ("PART = END", "vda_text_after_end"),
    ] {
        assert_eq!(failure(&file(body), "a.vda", M), reason, "{body:?}");
    }
    assert_eq!(failure(&file(""), "a.vda", None), "unit_required");
    assert_eq!(failure(&file("").replace("/ 20", "/ 19"), "a.vda", M), "vda_bad_header");
}

#[test]
fn a_lost_or_repeated_line_shows_in_the_sequence_numbers() {
    let text = file("P = POINT / 1.,2.,3.");
    assert_eq!(failure(&text.replace("00000220", "00000210"), "a.vda", M), "vda_sequence_not_increasing");
    assert_eq!(failure(&text.replace("00000220", "0000022X"), "a.vda", M), "vda_bad_sequence_number");
    assert_eq!(failure(&text.replace("00000220", "000002200"), "a.vda", M), "vda_line_too_long");
    let bare: String = text.lines().map(|l| format!("{}\n", l[..72].trim_end())).collect();
    let g = geometry(&bare, "a.vda", M);
    assert_eq!(g.notes.get("line_without_sequence_number"), Some(&23));
}

#[test]
fn hostile_input_and_digest() {
    let text = file("P = POINT / 1.,2.,3.\nC = CURVE / 1,0.,1.,2,1.,2.,3.,4.,5.,6.\nG = GROUP / 1,P");
    // The number of the last line may be cut: its statement is whole without it.
    let end = text.rfind("PART = END").unwrap() + "PART = END".len();
    hostile(&text[..end], "a.vda", M);
    over_budget(&text, "a.vda", M, 22);
    let g = geometry(&text, "a.vda", M);
    assert_eq!(
        g.canonical_digest().to_string(),
        "sha256:cd379718fc632721b58111253b4bebd80007dc51ec96189d4427b15714c3e7c0"
    );
    assert_ne!(geometry(&text, "a.vda", MM).canonical_digest(), g.canonical_digest());

    // $$ comment flood and long skipped parameter lists charge elements.
    let comments = file(&"$$ remark\n".repeat(120));
    over_budget(&comments, "a.vda", M, 50);
    let mut skip_body = String::from("G = GROUP / 1");
    for _ in 0..80 {
        skip_body.push_str(",\nP1");
    }
    over_budget(&file(&skip_body), "a.vda", M, 50);
}
