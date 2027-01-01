use super::image::png_rgba;
use super::*;
use crate::i18n::Lang;

#[test]
fn query_decodes_pairs() {
    let pairs = query_pairs("https://example.com/v1?q=a%20b&n=1");
    assert_eq!(
        pairs,
        vec![("q".into(), "a b".into()), ("n".into(), "1".into())]
    );
}

#[test]
fn pretty_json_and_form() {
    let json = pretty_body(Some("application/json"), r#"{"a":1}"#);
    assert!(json.contains("\n"));
    assert!(json.contains("\"a\""));
    let form = pretty_body(Some("application/x-www-form-urlencoded"), "a=1&b=c+d");
    assert_eq!(form, "a=1\nb=c d");
}

#[test]
fn pretty_image_hides_hex_until_raw() {
    let hex = "89 50 4e 47 ".to_string();
    let note = "解压失败，以下是原始字节。boom\n十六进制只显示前 4096 字节，共 8000 字节。";
    let pretty = image_body(true, true, hex.clone(), note.into(), 128, Lang::Zh);
    assert!(pretty.text.is_empty());
    assert_eq!(pretty.caption, "共 128 字节");
    assert!(pretty.note.contains("解压失败"), "{}", pretty.note);
    assert!(!pretty.note.contains("十六进制"), "{}", pretty.note);
    let raw = image_body(
        false,
        true,
        hex.clone(),
        "Hex shows the first 4096 of 8000 bytes.".into(),
        128,
        Lang::En,
    );
    assert_eq!(raw.text, hex);
    assert!(raw.caption.is_empty());
    assert!(raw.note.starts_with("Hex shows the first "));
    let plain = image_body(true, false, "{ }".into(), String::new(), 3, Lang::En);
    assert_eq!(plain.text, "{ }");
    assert!(plain.caption.is_empty());
}

#[test]
fn form_pairs_decode_and_keep_flags() {
    assert!(is_form(Some("application/x-www-form-urlencoded"), "a=1"));
    assert!(!is_form(Some("application/json"), "a=1&b=2"));
    assert_eq!(
        form_pairs("name=Ada+Lovelace&on=1"),
        vec![
            ("name".into(), "Ada Lovelace".into()),
            ("on".into(), "1".into()),
        ]
    );
}

#[test]
fn preview_keeps_a_small_icon_and_shrinks_a_large_one() {
    let mut png = vec![0u8; 24];
    png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    png[16..20].copy_from_slice(&80u32.to_be_bytes());
    png[20..24].copy_from_slice(&40u32.to_be_bytes());
    assert_eq!(image_pixel_size(&png), Some((80, 40)));
    assert_eq!(preview_box(80, 40), (80, 40));
    assert_eq!(preview_box(400, 200), (200, 100));
    assert_eq!(preview_box(100, 400), (50, 200));
    let mut gif = b"GIF89a".to_vec();
    gif.extend_from_slice(&16u16.to_le_bytes());
    gif.extend_from_slice(&32u16.to_le_bytes());
    assert_eq!(image_pixel_size(&gif), Some((16, 32)));
}

#[test]
fn ico_preview_extracts_png_and_decodes_dib_entries() {
    use std::io::Read;

    assert_eq!(image_extension("image/x-icon"), Some("ico"));
    assert_eq!(image_extension("image/vnd.microsoft.icon"), Some("ico"));
    assert_eq!(image_extension("image/ico; charset=binary"), Some("ico"));
    assert_eq!(image_extension("application/json"), None);

    // 1. Multi-entry ICO: 1x1 24-bit DIB + 2x2 32-bit BGRA DIB (picks 2x2)
    let mut dib_1x1 = Vec::new();
    dib_1x1.extend_from_slice(&40u32.to_le_bytes());
    dib_1x1.extend_from_slice(&1i32.to_le_bytes());
    dib_1x1.extend_from_slice(&2i32.to_le_bytes());
    dib_1x1.extend_from_slice(&1u16.to_le_bytes());
    dib_1x1.extend_from_slice(&24u16.to_le_bytes());
    dib_1x1.extend_from_slice(&[0u8; 24]);
    dib_1x1.extend_from_slice(&[0x11, 0x22, 0x33, 0x00]); // padded 24-bit row
    dib_1x1.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // AND mask row

    let mut dib_2x2 = Vec::new();
    dib_2x2.extend_from_slice(&40u32.to_le_bytes());
    dib_2x2.extend_from_slice(&2i32.to_le_bytes());
    dib_2x2.extend_from_slice(&4i32.to_le_bytes()); // height * 2
    dib_2x2.extend_from_slice(&1u16.to_le_bytes());
    dib_2x2.extend_from_slice(&32u16.to_le_bytes());
    dib_2x2.extend_from_slice(&[0u8; 24]);
    // Bottom row (y = 1): blue opaque, green semi-transparent
    dib_2x2.extend_from_slice(&[255, 0, 0, 255, 0, 255, 0, 128]);
    // Top row (y = 0): red opaque, transparent
    dib_2x2.extend_from_slice(&[0, 0, 255, 255, 0, 0, 0, 0]);
    dib_2x2.extend_from_slice(&[0u8; 8]); // AND mask (2 rows * 4 bytes)

    let off1 = 6 + 32;
    let off2 = off1 + dib_1x1.len();
    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0, 2, 0]);
    // Entry 1: 1x1
    ico.extend_from_slice(&[1, 1, 0, 0, 1, 0, 24, 0]);
    ico.extend_from_slice(&(dib_1x1.len() as u32).to_le_bytes());
    ico.extend_from_slice(&(off1 as u32).to_le_bytes());
    // Entry 2: 2x2
    ico.extend_from_slice(&[2, 2, 0, 0, 1, 0, 32, 0]);
    ico.extend_from_slice(&(dib_2x2.len() as u32).to_le_bytes());
    ico.extend_from_slice(&(off2 as u32).to_le_bytes());
    ico.extend_from_slice(&dib_1x1);
    ico.extend_from_slice(&dib_2x2);

    assert_eq!(image_pixel_size(&ico), Some((2, 2)));
    let png = ico_to_png(&ico).expect("valid 2x2 PNG from ICO");
    assert_eq!(image_pixel_size(&png), Some((2, 2)));
    // Verify IDAT decompresses to top-down RGBA rows
    let idat_pos = png.windows(4).position(|w| w == b"IDAT").unwrap();
    let idat_len = u32::from_be_bytes(png[idat_pos - 4..idat_pos].try_into().unwrap()) as usize;
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(&png[idat_pos + 4..idat_pos + 4 + idat_len])
        .read_to_end(&mut raw)
        .unwrap();
    assert_eq!(
        raw,
        vec![
            0, 255, 0, 0, 255, 0, 0, 0, 0, // top row: red opaque, transparent
            0, 0, 0, 255, 255, 0, 255, 0, 128, // bottom row: blue opaque, green 128
        ]
    );

    // 2. Legacy 32-bit BGR0 ICO where alpha channel is all zero and AND mask controls shape
    let mut bgr0 = Vec::new();
    bgr0.extend_from_slice(&40u32.to_le_bytes());
    bgr0.extend_from_slice(&2i32.to_le_bytes());
    bgr0.extend_from_slice(&2i32.to_le_bytes()); // 2x1 -> height*2 = 2
    bgr0.extend_from_slice(&1u16.to_le_bytes());
    bgr0.extend_from_slice(&32u16.to_le_bytes());
    bgr0.extend_from_slice(&[0u8; 24]);
    bgr0.extend_from_slice(&[0x10, 0x20, 0x30, 0, 0x40, 0x50, 0x60, 0]);
    bgr0.extend_from_slice(&[0b0100_0000, 0, 0, 0]); // x=0 opaque (0), x=1 transparent (1)
    let mut ico_bgr0 = Vec::new();
    ico_bgr0.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
    ico_bgr0.extend_from_slice(&[2, 1, 0, 0, 1, 0, 32, 0]);
    ico_bgr0.extend_from_slice(&(bgr0.len() as u32).to_le_bytes());
    ico_bgr0.extend_from_slice(&22u32.to_le_bytes());
    ico_bgr0.extend_from_slice(&bgr0);
    let png_bgr0 = ico_to_png(&ico_bgr0).expect("valid BGR0 ICO");
    let idat_pos = png_bgr0.windows(4).position(|w| w == b"IDAT").unwrap();
    let idat_len =
        u32::from_be_bytes(png_bgr0[idat_pos - 4..idat_pos].try_into().unwrap()) as usize;
    let mut raw_bgr0 = Vec::new();
    flate2::read::ZlibDecoder::new(&png_bgr0[idat_pos + 4..idat_pos + 4 + idat_len])
        .read_to_end(&mut raw_bgr0)
        .unwrap();
    assert_eq!(
        raw_bgr0,
        vec![0, 0x30, 0x20, 0x10, 255, 0x60, 0x50, 0x40, 0]
    );

    // 3. Embedded 256x256 PNG inside ICO (directory width/height 0 == 256)
    let embedded = png_rgba(256, 256, &vec![0u8; 256 * 256 * 4]).unwrap();
    let mut ico_png = Vec::new();
    ico_png.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
    ico_png.extend_from_slice(&[0, 0, 0, 0, 1, 0, 32, 0]);
    ico_png.extend_from_slice(&(embedded.len() as u32).to_le_bytes());
    ico_png.extend_from_slice(&22u32.to_le_bytes());
    ico_png.extend_from_slice(&embedded);
    assert_eq!(image_pixel_size(&ico_png), Some((256, 256)));
    assert_eq!(preview_box(256, 256), (200, 200));
    assert_eq!(ico_to_png(&ico_png).as_deref(), Some(embedded.as_slice()));

    // 4. Truncated / invalid bytes return None
    assert_eq!(image_pixel_size(b"\x00\x00\x01\x00\x01\x00truncated"), None);
    assert_eq!(ico_to_png(b"not an icon"), None);
}

#[test]
fn multipart_form_data_extracts_text_and_file_parts() {
    let ct = Some("multipart/form-data; boundary=----ZniffBoundary7MA4YWxkTrZu0gW");
    let raw = b"------ZniffBoundary7MA4YWxkTrZu0gW\r\n\
Content-Disposition: form-data; name=\"scene\"\r\n\r\n\
avatar\r\n\
------ZniffBoundary7MA4YWxkTrZu0gW\r\n\
Content-Disposition: form-data; name=\"file\"; filename=\"logo.png\"\r\n\
Content-Type: image/png\r\n\r\n\
\x89PNG\r\n\x1a\n\r\n\
------ZniffBoundary7MA4YWxkTrZu0gW--\r\n";
    let pairs = multipart_pairs(ct, raw).expect("multipart pairs");
    assert_eq!(pairs.len(), 2);
    assert_eq!(pairs[0], ("scene".to_string(), "avatar".to_string()));
    assert_eq!(pairs[1].0, "file");
    assert!(pairs[1].1.contains("logo.png"));
    assert!(pairs[1].1.contains("image/png"));
}

#[test]
fn graphql_protobuf_msgpack_and_body_search_work() {
    let gql_json = r#"{"operationName":"GetUser","query":"query GetUser($id: ID!) { user(id: $id) { id name profile { avatar } } }","variables":{"id":"42"}}"#;
    let pretty = pretty_body(Some("application/json"), gql_json);
    assert!(pretty.contains("# operationName: GetUser"));
    assert!(pretty.contains("query GetUser($id: ID!) {"));
    assert!(pretty.contains("  user(id: $id) {"));
    assert!(pretty.contains("    id"));
    assert!(pretty.contains("# variables\n{\n  \"id\": \"42\"\n}"));

    // Protobuf wire: field #1 varint 150 (0x08 0x96 0x01), field #2 string "zniff" (0x12 0x05 b"zniff")
    let proto = b"\x08\x96\x01\x12\x05zniff";
    let decoded_proto =
        pretty_binary_body(Some("application/x-protobuf"), proto).expect("protobuf decode");
    assert!(decoded_proto.contains("field #1 (varint): 150"));
    assert!(decoded_proto.contains("field #2 (string): \"zniff\""));

    // gRPC frame: 0x00 (uncompressed) + 0x0000000a (10 bytes) + proto
    let mut grpc = vec![0x00, 0x00, 0x00, 0x00, proto.len() as u8];
    grpc.extend_from_slice(proto);
    let decoded_grpc =
        pretty_binary_body(Some("application/grpc+proto"), &grpc).expect("grpc decode");
    assert!(decoded_grpc.contains("field #1 (varint): 150"));
    assert!(decoded_grpc.contains("field #2 (string): \"zniff\""));

    // MessagePack: {"ok": true, "n": 7} -> 0x82 (map 2), 0xa2 "ok", 0xc3 (true), 0xa1 "n", 0x07
    let msgpack = b"\x82\xa2ok\xc3\xa1n\x07";
    let decoded_mp =
        pretty_binary_body(Some("application/msgpack"), msgpack).expect("msgpack decode");
    assert!(decoded_mp.contains("\"ok\": true"));
    assert!(decoded_mp.contains("\"n\": 7"));

    let (hits, filtered) = filter_body_lines("alpha\nBeta match\ngamma MATCH two", "match");
    assert_eq!(hits, 2);
    assert_eq!(filtered, "[L2] Beta match\n[L3] gamma MATCH two");
}

#[test]
fn graphql_operations_extract_explicit_inferred_anonymous_and_batched() {
    let explicit =
        br#"{"operationName":"GetUser","query":"query GetUser($id:ID!){user(id:$id){name}}"}"#;
    assert_eq!(graphql_operations("/graphql", explicit), vec!["GetUser"]);
    assert_eq!(
        graphql_operation_label("/graphql", explicit).as_deref(),
        Some("GetUser")
    );

    let inferred = br#"{"query":"mutation UpdateCart($input: CartInput!) { updateCart(input: $input) { id } }"}"#;
    assert_eq!(graphql_operations("/graphql", inferred), vec!["UpdateCart"]);

    let anon = br#"{"query":"{ viewer { id } }"}"#;
    assert_eq!(graphql_operations("/graphql", anon), vec!["anonymous"]);

    let batched = br#"[{"operationName":"GetHeader","query":"query GetHeader{h}"},{"query":"query GetFooter { f }"}]"#;
    assert_eq!(
        graphql_operations("/graphql", batched),
        vec!["GetHeader", "GetFooter"]
    );
    assert_eq!(
        graphql_operation_label("/graphql", batched).as_deref(),
        Some("GetHeader, GetFooter")
    );

    let get_query = "/graphql?query=query%20ViewerProfile%20%7B%20me%20%7B%20id%20%7D%20%7D";
    assert_eq!(graphql_operations(get_query, b""), vec!["ViewerProfile"]);

    let pct_key = "/graphql?%71uery=query%20PctKeyOp%20%7B%20id%20%7D";
    assert_eq!(graphql_operations(pct_key, b""), vec!["PctKeyOp"]);

    let non_gql = br#"{"id":1,"status":200,"nested":{"ok":true}}"#;
    assert!(graphql_operations("/v1/orders?page=2&limit=50", non_gql).is_empty());
    assert!(graphql_operations("/v1/orders?QUERY=foo", b"").is_empty());
}

#[test]
fn pretty_body_with_json_and_ascii_search_preserve_exact_semantics() {
    let gql =
        r#"{"query":"query GetUser{user{id}}","operationName":"GetUser","variables":{"id":7}}"#;
    let (pretty, parsed) = pretty_body_with_json(Some("application/json"), gql);
    assert!(pretty.contains("# operationName: GetUser"));
    let val = parsed.expect("parsed JSON AST");
    assert_eq!(pretty_graphql_value(&val), Some(pretty.clone()));

    let (plain_out, plain_val) = pretty_body_with_json(Some("text/plain"), "hello vicanso");
    assert_eq!(plain_out, "hello vicanso");
    assert!(plain_val.is_none());

    // Minimal msgpack map {"a": 1} -> 0x81 0xa1 b'a' 0x01
    let mp = [0x81_u8, 0xa1, b'a', 0x01];
    let (mp_pretty, mp_val) = pretty_body_with_json(None, "ignored");
    let _ = (mp_pretty, mp_val);
    let (mp_text, mp_json) = pretty_binary_body_with_json(Some("application/msgpack"), &mp);
    assert_eq!(mp_json, Some(serde_json::json!({"a": 1})));
    assert!(mp_text.unwrap().contains("\"a\": 1"));

    let body = "alpha\nAPI.VICANSO.DEV match MATCH\nCafé latte\ngamma";
    let (ascii_hits, ascii_lines) = filter_body_lines(body, "match");
    assert_eq!(ascii_hits, 2);
    assert_eq!(ascii_lines, "[L2] API.VICANSO.DEV match MATCH");

    let (uni_hits, uni_lines) = filter_body_lines(body, "CAFÉ");
    assert_eq!(uni_hits, 1);
    assert_eq!(uni_lines, "[L3] Café latte");

    assert_eq!(
        find_bytes_ascii_ignore_case(b"host: api.vicanso.dev", b"VICANSO.DEV", 0),
        Some(10)
    );
    assert_eq!(
        find_bytes_ascii_ignore_case(b"host: api.vicanso.dev", b"VICANSO", 15),
        None
    );
}
