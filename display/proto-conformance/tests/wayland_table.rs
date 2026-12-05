//! Verifies 1-to-1 correspondence between `docs/features/display/proto.md`
//! (both the 6-row Wayland comparison table and the 18 numbered requirements)
//! and `kosmo_proto::InterfaceId::ALL` / `kosmo_proto_conformance::REQUIREMENTS`.

use std::fs;
use std::path::{Path, PathBuf};

use kosmo_proto::InterfaceId;
use kosmo_proto_conformance::{REQUIREMENT_COUNT, REQUIREMENTS};

fn repo_root() -> Option<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

fn interface_doc_name(iface: InterfaceId) -> &'static str {
    match iface {
        InterfaceId::Session => "Session",
        InterfaceId::Buffer => "Buffer",
        InterfaceId::Surface => "Surface",
        InterfaceId::AppView => "AppView",
        InterfaceId::Seat => "Seat",
        InterfaceId::Keyboard => "Keyboard",
    }
}

fn extract_section<'a>(doc: &'a str, heading: &str) -> Option<&'a str> {
    let start = doc.find(heading)?;
    let after_heading = &doc[start + heading.len()..];
    if let Some(next_rel) = after_heading.find("\n## ") {
        Some(&after_heading[..next_rel])
    } else {
        Some(after_heading)
    }
}

fn parse_table_rows(section: &str) -> (Vec<String>, Vec<Vec<String>>) {
    let table_lines: Vec<&str> = section
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('|') && line.ends_with('|'))
        .collect();
    assert!(
        table_lines.len() >= 3,
        "expected markdown table with header, separator, and rows"
    );

    let split_cells = |line: &str| -> Vec<String> {
        line.trim_matches('|')
            .split('|')
            .map(|cell| cell.trim().to_string())
            .collect()
    };

    let headers = split_cells(table_lines[0]);
    let rows = table_lines[2..]
        .iter()
        .map(|line| split_cells(line))
        .collect();
    (headers, rows)
}

fn read_proto_doc() -> String {
    let root = repo_root();
    assert!(
        root.is_some(),
        "crate sits two levels below repository root"
    );
    let doc_path = root
        .unwrap_or_default()
        .join("docs/features/display/proto.md");
    let content = fs::read_to_string(&doc_path);
    assert!(
        content.is_ok(),
        "failed to read {}: {:?}",
        doc_path.display(),
        content.err()
    );
    content.unwrap_or_default()
}

#[test]
fn wayland_comparison_table_matches_core_interfaces_one_to_one() {
    let doc = read_proto_doc();

    assert!(
        doc.contains("v0 (provisional)"),
        "docs/features/display/proto.md must state `v0 (provisional)` stability status"
    );

    let section = extract_section(&doc, "## Wayland comparison table");
    assert!(
        section.is_some(),
        "missing heading `## Wayland comparison table` in docs/features/display/proto.md"
    );
    let (headers, rows) = parse_table_rows(section.unwrap_or_default());
    assert_eq!(
        headers,
        [
            "Object",
            "Number",
            "Status",
            "Wayland",
            "Difference",
            "Difficulty"
        ],
        "Wayland comparison table headers mismatch"
    );
    assert_eq!(
        rows.len(),
        InterfaceId::ALL.len(),
        "Wayland comparison table must have exactly {} rows",
        InterfaceId::ALL.len()
    );

    for (row, iface) in rows.iter().zip(InterfaceId::ALL.iter()) {
        assert_eq!(row.len(), 6, "unexpected column count in row: {row:?}");
        let object = &row[0];
        let parsed_num = row[1].parse::<u16>();
        assert!(
            parsed_num.is_ok(),
            "invalid interface number `{}`: {:?}",
            row[1],
            parsed_num.err()
        );
        let number = parsed_num.unwrap_or(0);
        let status = &row[2];
        let wayland = &row[3];
        let difference = &row[4];
        let difficulty = &row[5];

        assert_eq!(object, interface_doc_name(*iface));
        assert_eq!(number, iface.number());
        assert_eq!(status, "v0 (provisional)");
        assert!(!wayland.is_empty(), "empty Wayland column for {object}");
        assert!(
            !difference.is_empty(),
            "empty Difference column for {object}"
        );
        assert!(
            matches!(difficulty.as_str(), "Low" | "Medium" | "High"),
            "unexpected Difficulty `{difficulty}` for {object}"
        );

        if *iface == InterfaceId::Buffer {
            for fourcc in ["ABGR8888", "XRGB8888", "RGB565", "ARGB8888"] {
                assert!(
                    difference.contains(fourcc) || wayland.contains(fourcc),
                    "Buffer row must document DRM fourcc `{fourcc}`"
                );
            }
            let lower_diff = difference.to_ascii_lowercase();
            assert!(
                lower_diff.contains("premultiplied"),
                "Buffer row must document premultiplied format notes"
            );
        }
    }
}

#[test]
fn numbered_requirements_match_conformance_inventory_one_to_one() {
    let doc = read_proto_doc();

    let section = extract_section(&doc, "## Conformance requirements");
    assert!(
        section.is_some(),
        "missing heading `## Conformance requirements` in docs/features/display/proto.md"
    );
    let mut doc_numbers = Vec::new();
    for line in section.unwrap_or_default().lines().map(str::trim) {
        if let Some((num_part, rest)) = line.split_once(". ")
            && !num_part.is_empty()
            && num_part.bytes().all(|b| b.is_ascii_digit())
            && !rest.is_empty()
        {
            let parsed = num_part.parse::<u8>();
            assert!(
                parsed.is_ok(),
                "invalid requirement number `{num_part}`: {:?}",
                parsed.err()
            );
            doc_numbers.push(parsed.unwrap_or(0));
        }
    }

    let expected: Vec<u8> = REQUIREMENTS.iter().map(|req| req.number).collect();
    assert_eq!(doc_numbers.len(), REQUIREMENT_COUNT);
    assert_eq!(
        doc_numbers, expected,
        "numbered requirements in docs/features/display/proto.md must match REQUIREMENTS 1..=18"
    );
}
