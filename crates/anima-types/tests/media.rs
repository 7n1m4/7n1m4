// SPDX-License-Identifier: MIT

use std::sync::Arc;

use anima_types::{
    validate_chat_attachments, validate_vision_metadata, AttachmentDescriptor, ChatSendRequest,
    VisionDescribeRequest,
};

fn attachment(mime_type: &str, len: usize) -> AttachmentDescriptor {
    AttachmentDescriptor {
        mime_type: mime_type.into(),
        data: Arc::from(vec![0x5a; len]),
        file_name: None,
        url: None,
    }
}

fn send(
    content: &str,
    attachments: Vec<AttachmentDescriptor>,
    trigger_only: bool,
) -> ChatSendRequest {
    ChatSendRequest {
        session_id: "session".into(),
        content: content.into(),
        gen_ui: false,
        persona: None,
        attachments,
        tools_enabled: false,
        trigger_only,
        scene_hint: None,
    }
}

fn vision(image: Vec<u8>, mime_type: &str, prompt: Option<String>) -> VisionDescribeRequest {
    VisionDescribeRequest {
        provider_id: None,
        model: None,
        image: Arc::from(image),
        mime_type: mime_type.into(),
        prompt,
        timeout_ms: None,
    }
}

#[test]
fn decoded_attachments_accept_four_96_kib_and_three_128_kib_images() {
    assert_eq!(validate_chat_attachments(&[]), Ok(()));
    let four_96_kib = (0..4)
        .map(|_| attachment("image/png", 96 * 1024))
        .collect::<Vec<_>>();
    assert_eq!(validate_chat_attachments(&four_96_kib), Ok(()));

    let three_128_kib = (0..3)
        .map(|_| attachment("image/jpeg", 128 * 1024))
        .collect::<Vec<_>>();
    assert_eq!(validate_chat_attachments(&three_128_kib), Ok(()));
}

#[test]
fn attachment_metadata_validation_preserves_legacy_error_order_before_payload_checks() {
    let mut invalid_mime_and_large_data = attachment("image/avif", 128 * 1024 + 1);
    invalid_mime_and_large_data.file_name = Some("x".repeat(257));
    assert_eq!(
        invalid_mime_and_large_data.validate_metadata(),
        Err("unsupported attachment MIME type")
    );

    let mut overlong_name_and_large_data = attachment("image/png", 128 * 1024 + 1);
    overlong_name_and_large_data.file_name = Some("x".repeat(257));
    assert_eq!(
        overlong_name_and_large_data.validate_metadata(),
        Err("attachment file name too long")
    );

    let mut overlong_url_and_large_data = attachment("image/png", 128 * 1024 + 1);
    overlong_url_and_large_data.url = Some("u".repeat(2049));
    assert_eq!(
        overlong_url_and_large_data.validate_metadata(),
        Err("attachment URL too long")
    );

    let valid_metadata_large_data = attachment("image/png", 128 * 1024 + 1);
    assert_eq!(valid_metadata_large_data.validate_metadata(), Ok(()));
    assert_eq!(
        valid_metadata_large_data.validate(),
        Err("attachment too large")
    );
}

#[test]
fn vision_metadata_validation_runs_mime_empty_image_and_prompt_checks_without_bytes() {
    let oversized_prompt = "x".repeat(2049);
    assert_eq!(
        validate_vision_metadata("image/avif", false, Some(oversized_prompt.as_str())),
        Err("vision.describe: unsupported image MIME type")
    );
    assert_eq!(
        validate_vision_metadata("image/png", false, Some(oversized_prompt.as_str())),
        Err("vision.describe: missing image")
    );
    assert_eq!(
        validate_vision_metadata("image/png", true, Some(oversized_prompt.as_str())),
        Err("vision.describe: prompt too large (max 2 KiB)")
    );
    let exact_prompt = "x".repeat(2048);
    assert_eq!(
        validate_vision_metadata("IMAGE/PNG", true, Some(exact_prompt.as_str())),
        Ok(())
    );
}
#[test]
fn decoded_attachments_reject_excess_count_individual_and_total_bytes() {
    let too_many = (0..5)
        .map(|_| attachment("image/png", 1))
        .collect::<Vec<_>>();
    assert_eq!(
        validate_chat_attachments(&too_many),
        Err("too many attachments")
    );
    assert_eq!(
        attachment("image/png", 128 * 1024 + 1).validate(),
        Err("attachment too large")
    );

    let over_total = [
        attachment("image/gif", 128 * 1024),
        attachment("image/gif", 128 * 1024),
        attachment("image/gif", 128 * 1024),
        attachment("image/gif", 1),
    ];
    assert_eq!(
        validate_chat_attachments(&over_total),
        Err("attachments too large")
    );
}

#[test]
fn attachment_file_names_and_urls_are_bounded_by_utf8_bytes_not_characters() {
    let mut exact_limits = attachment("image/webp", 1);
    exact_limits.file_name = Some("é".repeat(128));
    exact_limits.url = Some("é".repeat(1024));
    assert_eq!(exact_limits.validate(), Ok(()));

    let mut name_over = attachment("image/png", 1);
    name_over.file_name = Some(format!("{}x", "é".repeat(128)));
    assert_eq!(name_over.validate(), Err("attachment file name too long"));

    let mut url_over = attachment("image/png", 1);
    url_over.url = Some(format!("{}x", "é".repeat(1024)));
    assert_eq!(url_over.validate(), Err("attachment URL too long"));
}

#[test]
fn attachment_mime_allowlist_is_case_insensitive_without_accepting_other_types() {
    for mime in ["IMAGE/PNG", "Image/Jpeg", "iMaGe/WeBp", "IMAGE/GIF"] {
        assert_eq!(attachment(mime, 1).validate(), Ok(()), "{mime}");
    }
    for mime in [
        "application/pdf",
        "image/avif",
        " image/png ",
        "image/png;charset=utf-8",
    ] {
        assert_eq!(
            attachment(mime, 1).validate(),
            Err("unsupported attachment MIME type"),
            "{mime}"
        );
    }
}

#[test]
fn attachment_validation_accepts_empty_and_arbitrary_raw_bytes() {
    assert_eq!(attachment("image/png", 0).validate(), Ok(()));
    let raw = AttachmentDescriptor {
        mime_type: "image/png".into(),
        data: Arc::from([0x00, 0xff, 0x80, b'\n', b'!', b'/', 0x00]),
        file_name: None,
        url: None,
    };
    assert_eq!(raw.validate(), Ok(()));
}

#[test]
fn chat_send_accepts_attachment_only_and_trigger_only_but_not_whitespace_only() {
    assert_eq!(
        send("", vec![attachment("image/png", 1)], false).validate(),
        Ok(())
    );
    assert_eq!(send("", vec![], true).validate(), Ok(()));
    assert_eq!(send(" \n\t\u{2003} ", vec![], true).validate(), Ok(()));
    assert_eq!(
        send(" \n\t\u{2003} ", vec![], false).validate(),
        Err("empty content")
    );
    assert_eq!(send("  text  ", vec![], false).validate(), Ok(()));
}

#[test]
fn chat_send_rejects_invalid_attachments_even_for_trigger_only_turns() {
    assert_eq!(
        send("", vec![attachment("image/png", 128 * 1024 + 1)], true).validate(),
        Err("attachment too large")
    );
}

#[test]
fn vision_accepts_raw_image_bytes_and_exact_image_and_prompt_limits() {
    assert_eq!(
        vision(vec![0x00, 0xff, 0x80, b'\n'], " IMAGE/PNG ", None).validate(),
        Ok(())
    );
    assert_eq!(
        vision(vec![0; 384 * 1024], "image/webp", Some("é".repeat(1024))).validate(),
        Ok(())
    );
}

#[test]
fn vision_rejects_missing_or_oversized_images_unsupported_mime_and_long_prompt() {
    assert_eq!(
        vision(vec![], "image/png", None).validate(),
        Err("vision.describe: missing image")
    );
    assert_eq!(
        vision(vec![0; 384 * 1024 + 1], "image/png", None).validate(),
        Err("vision.describe: image too large (max 384 KiB decoded)")
    );
    assert_eq!(
        vision(vec![1], "image/avif", None).validate(),
        Err("vision.describe: unsupported image MIME type")
    );
    assert_eq!(
        vision(vec![1], "image/png", Some(format!("{}x", "é".repeat(1024)))).validate(),
        Err("vision.describe: prompt too large (max 2 KiB)")
    );
}
