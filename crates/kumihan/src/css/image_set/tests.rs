use super::*;
use crate::css::{map_urls, StyleSheet};

#[test]
fn the_sharpest_candidate_up_to_twice_is_picked() {
    let picked = |value: &str| image_url(value);
    assert_eq!(
        picked("image-set(url(a.png) 1x, url(b.png) 2x)").as_deref(),
        Some("b.png")
    );
    // 2 倍を超える分は 2 倍と同じで、先の候補。文字列でも書ける。
    assert_eq!(
        picked("-webkit-image-set(\"a.png\" 2x, \"b.png\" 4x)").as_deref(),
        Some("a.png")
    );
    assert_eq!(
        picked("IMAGE-SET('a.png', 'b.png' 144dpi)").as_deref(),
        Some("b.png")
    );
    assert_eq!(
        picked("image-set('a.png' 1dppx, 'b.png' 76dpcm)").as_deref(),
        Some("b.png")
    );
    // 読めない種類と、画像でない候補と、読めない解像度は飛ばす。
    assert_eq!(
        picked("image-set('a.jxl' type('image/jxl') 2x, 'b.png' type('image/png'))").as_deref(),
        Some("b.png")
    );
    assert_eq!(
        picked("image-set(linear-gradient(red, blue) 2x, 'a.png' 0x, 'b,(.png' 1x)").as_deref(),
        Some("b,(.png")
    );
    assert_eq!(picked("image-set()"), None);
    assert_eq!(picked("image-set('a.png'"), None);
    assert_eq!(picked("my-image-set('a.png')"), None);
    // `url()` が先にあれば、今までどおりそれ。
    assert_eq!(
        picked("url(a.png), image-set('b.png' 2x)").as_deref(),
        Some("a.png")
    );
}

#[test]
fn strings_in_an_image_set_are_references() {
    let map = |css: &str| map_urls(css, true, |url| Some(format!("d/{url}"))).into_owned();
    assert_eq!(
        map(
            "p { a: image-set(\"a.png\" type(\"image/png\") 1x, url(b.png) 2x); content: \"c\" }"
        ),
        "p { a: image-set(\"d/a.png\" type(\"image/png\") 1x, url(\"d/b.png\") 2x); content: \"c\" }"
    );
    assert_eq!(
        map("p { a: -webkit-image-set('a.png' 1x) } q { b: f(\"x\") }"),
        "p { a: -webkit-image-set('d/a.png' 1x) } q { b: f(\"x\") }"
    );
}

#[test]
fn a_data_string_in_an_image_set_is_named_like_a_url() {
    let data = "data:image/png,0123456789012345678901234567890123456789";
    let css = StyleSheet::parse(&format!(
        "p {{ background-image: image-set(\"{data}\" 1x) }}"
    ));
    assert_eq!(css.data_urls.len(), 1);
    assert!(css.data_urls.values().all(|url| &**url == data));
}
