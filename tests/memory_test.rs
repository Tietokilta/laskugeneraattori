mod common;

use axum::http::StatusCode;
use axum_test::multipart::{MultipartForm, Part};
use common::{
    TEST_IP, TEST_IP_HEADER, create_test_server, fixtures::invoice_with_attachment_descriptions,
    load_test_file,
};

/// Returns the current process resident set size in KiB from Linux procfs.
#[cfg(target_os = "linux")]
fn current_rss_kib() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").expect("read /proc/self/status");
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb = rest
                .split_whitespace()
                .next()
                .expect("VmRSS numeric value")
                .parse::<usize>()
                .expect("parse VmRSS");
            return kb;
        }
    }
    panic!("VmRSS not found in /proc/self/status");
}

/// Inserts a distinct JPEG COM (comment) segment right after the SOI marker so
/// Typst treats each image as a distinct attachment while still decoding the full image.
fn unique_jpeg(base: &[u8], id: usize) -> Vec<u8> {
    assert!(base.starts_with(&[0xFF, 0xD8]), "expected JPEG SOI marker");
    let tag = format!("invoice-mem-test-{id:08}");
    let payload_len = (tag.len() + 2) as u16;

    let mut out = Vec::with_capacity(base.len() + 4 + tag.len());
    out.extend_from_slice(&base[..2]);
    out.push(0xFF);
    out.push(0xFE);
    out.extend_from_slice(&payload_len.to_be_bytes());
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(&base[2..]);
    out
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn repeated_invoice_renders_do_not_grow_rss_unboundedly() {
    // Isolate and auto-clean temporary PDFs written when MAILGUN_DISABLE=true.
    let tmp_dir = tempfile::TempDir::new().expect("create scoped temp dir");
    std::env::set_var("TMPDIR", tmp_dir.path());

    let server = create_test_server().await;
    let base_jpg = load_test_file("test.jpg");

    let render_once = |idx: usize, include_corrupt_tail: bool| {
        let server = &server;
        let base_jpg = &base_jpg;
        async move {
            let mut descriptions = vec!["Receipt 1", "Receipt 2", "Receipt 3", "Receipt 4"];
            if include_corrupt_tail {
                descriptions.push("Corrupt tail");
            }
            let invoice = invoice_with_attachment_descriptions(descriptions);
            let mut form = MultipartForm::new().add_part(
                "data",
                Part::bytes(invoice.to_string().into_bytes()).mime_type("application/json"),
            );
            for j in 0..4 {
                let unique_id = idx * 10 + j;
                form = form.add_part(
                    "attachments",
                    Part::bytes(unique_jpeg(base_jpg, unique_id))
                        .file_name(format!("receipt-{unique_id}.jpg")),
                );
            }
            if include_corrupt_tail {
                form = form.add_part(
                    "attachments",
                    Part::bytes(b"not a jpeg".to_vec()).file_name(format!("corrupt-{idx}.jpg")),
                );
            }

            let response = server
                .post("/invoices")
                .add_header(TEST_IP_HEADER, TEST_IP)
                .multipart(form)
                .await;
            let expected = if include_corrupt_tail {
                StatusCode::INTERNAL_SERVER_ERROR
            } else {
                StatusCode::CREATED
            };
            response.assert_status(expected);
        }
    };

    // Warm up fonts, allocator arenas, and HTTP stack
    for i in 0..2 {
        render_once(i, false).await;
    }
    let baseline_kib = current_rss_kib();

    // 1. Successful renders exercise both typst::compile and typst_pdf::pdf eviction.
    for i in 2..14 {
        render_once(i, false).await;
    }
    let after_ok_kib = current_rss_kib();
    let ok_growth_kib = after_ok_kib.saturating_sub(baseline_kib);
    assert!(
        ok_growth_kib < 24 * 1024,
        "RSS grew by {} MiB across 12 successful renders (baseline {} MiB -> {} MiB)",
        ok_growth_kib / 1024,
        baseline_kib / 1024,
        after_ok_kib / 1024
    );

    // 2. Failed compiles never reach typst_pdf::pdf, so this verifies compile-path eviction.
    for i in 14..24 {
        render_once(i, true).await;
    }
    let after_err_kib = current_rss_kib();
    let err_growth_kib = after_err_kib.saturating_sub(after_ok_kib);
    assert!(
        err_growth_kib < 24 * 1024,
        "RSS grew by {} MiB across 10 failed compiles (after_ok {} MiB -> {} MiB)",
        err_growth_kib / 1024,
        after_ok_kib / 1024,
        after_err_kib / 1024
    );
}
