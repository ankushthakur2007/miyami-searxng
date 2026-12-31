//! The image engines (stock images, icons, image search): the request of a
//! search, and the results of a saved answer (`tests/fixtures/<module>/`).
//!
//! picjumbo, artic, flaticon and magnific block the test host and giphy hides
//! its key: their answers are the format upstream's parsers read.

use std::collections::HashMap;
use std::sync::Arc;

use sxn_core::engine::{Engine, SearchContext};
use sxn_core::http::HttpClient;
use sxn_core::model::{Image, ResultKind, SafeSearch, SearchResult, TimeRange};
use sxn_core::settings::EngineSettings;
use sxn_engines::fam_images::{cse_token, magnific_challenge, Images, Request};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// The engine of an upstream module with more settings (YAML lines).
fn engine(name: &str, module: &str, extra: &str) -> Images {
    let settings: EngineSettings =
        serde_yaml::from_str(&format!("name: {name}\nengine: {module}\n{extra}")).unwrap();
    Images::new(module, settings).unwrap().unwrap()
}

fn ctx(query: &str, pageno: usize) -> SearchContext {
    SearchContext {
        query: query.into(),
        pageno,
        safesearch: SafeSearch::Off,
        time_range: None,
        language: "all".into(),
        locale: None,
        http: Arc::new(HttpClient::new(&Default::default()).unwrap()),
        deadline: None,
        params: HashMap::new(),
        settings: Arc::new(EngineSettings::default()),
    }
}

/// Page 2 of a search with a time range.
fn ctx2(query: &str, range: TimeRange) -> SearchContext {
    SearchContext {
        time_range: Some(range),
        ..ctx(query, 2)
    }
}

fn parse(engine: &Images, fixture_name: &str, query: &str) -> Vec<SearchResult> {
    engine.parse(&fixture(fixture_name), query).unwrap()
}

fn image(result: &SearchResult) -> &Image {
    match &result.kind {
        ResultKind::Image(image) => image,
        other => panic!("not an image: {other:?}"),
    }
}

fn meta<'a>(result: &'a SearchResult, key: &str) -> Option<&'a str> {
    let metadata = result.metadata.as_ref()?;
    let (_, value) = metadata.iter().find(|(known, _)| known == key)?;
    Some(value)
}

fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    let (_, value) = request.headers.iter().find(|(known, _)| *known == name)?;
    Some(value)
}

#[test]
fn px500() {
    let engine = engine("500px", "500px", "");
    let results = parse(&engine, "500px/search.json", "mountain");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.url, "https://500px.com/photo/R6d7laicGm");
    assert_eq!(first.title, "small granary");
    assert_eq!(first.content, "small wooden granary in mountainside");
    assert_eq!(first.category, "images");
    assert!(first.thumbnail.as_deref().unwrap().contains("?s=1&"));
    assert!(first.img_src.as_deref().unwrap().contains("?s=2&"));
    assert_eq!(image(first).resolution, "3008x4212");
    assert_eq!(image(first).author, "António Costa");
    assert_eq!(meta(first, "width"), Some("3008"));

    let request = engine.request(&ctx("mountain", 2), &[]);
    assert_eq!(request.url, "https://api-neo.500px.com/graphql");
    let body: serde_json::Value = serde_json::from_str(request.json.as_deref().unwrap()).unwrap();
    // base64("pos-29") with the newline of Python's base64 codec
    assert_eq!(body["variables"]["after"], "cG9zLTI5\n");
    assert_eq!(body["variables"]["keyword"], "mountain");
    assert_eq!(body["variables"]["first"], 30);
    assert!(body["query"].as_str().unwrap().contains("searchResource("));
}

#[test]
fn www1x() {
    let engine = engine("1x", "www1x", "");
    let results = parse(&engine, "www1x/search.xml", "mountain");
    assert_eq!(results.len(), 5);
    // a profile: the title is its attribute
    assert_eq!(results[0].url, "https://1x.com/xiaoganghe");
    assert_eq!(results[0].title, "Mountain Cloud");
    assert_eq!(
        results[0].thumbnail.as_deref(),
        Some("https://gallery.1x.com/images/profile/7e5a639b4ed0b6c601f0e19d57b43889-square.jpg")
    );
    assert_eq!(results[2].url, "https://1x.com/photo/48107");
    assert_eq!(results[2].img_src, results[2].thumbnail);
    assert!(matches!(results[2].kind, ResultKind::Image(_)));

    let request = engine.request(&ctx("snow mountain", 1), &[]);
    assert_eq!(
        request.url,
        "https://1x.com/backend/search.php?q=snow+mountain"
    );
}

#[test]
fn pexels() {
    let engine = engine("pexels", "pexels", "");
    let results = parse(&engine, "pexels/search.json", "mountain");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://www.pexels.com/photo/woman-admiring-snow-capped-mountain-view-36687007/"
    );
    assert_eq!(first.title, "Woman admiring snow-capped mountain view");
    assert!(first.content.starts_with("A woman in a coat"));
    assert!(first.thumbnail.as_deref().unwrap().ends_with("&h=130"));
    assert!(first
        .img_src
        .as_deref()
        .unwrap()
        .contains("dl=pexels-image-hunter"));
    assert_eq!(image(first).resolution, "3456x5184");

    let request = engine.request(&ctx2("mountain", TimeRange::Week), &["key".into()]);
    assert_eq!(
        request.url,
        "https://www.pexels.com/en-us/api/v3/search/photos?query=mountain&page=2&per_page=20&date_from=last_week"
    );
    assert_eq!(header(&request, "secret-key"), Some("key"));
}

#[test]
fn picjumbo() {
    let engine = engine("picjumbo", "picjumbo", "");
    let results = parse(&engine, "picjumbo/search.html", "mountain");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.url, "https://picjumbo.com/mountain-lake-at-sunrise/");
    assert_eq!(first.title, "Mountain Lake at Sunrise");
    assert_eq!(first.content, "mountain, lake, sunrise");
    assert_eq!(
        first.thumbnail.as_deref(),
        Some(
            "https://picjumbo.com/wp-content/uploads/mountain-lake-at-sunrise.jpg?w=600&quality=70"
        )
    );
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://picjumbo.com/wp-content/uploads/mountain-lake-at-sunrise.jpg?w=10000&quality=100")
    );
    assert_eq!(results[1].content, "");

    let request = engine.request(&ctx("snow mountain", 2), &[]);
    assert_eq!(
        request.url,
        "https://picjumbo.com/search/snow%20mountain/page/2"
    );
}

#[test]
fn pinterest() {
    let engine = engine("pinterest", "pinterest", "");
    let results = parse(&engine, "pinterest/search.json", "mountain");
    // the story is left out
    assert_eq!(results.len(), 4);
    let first = &results[0];
    // no title: the visual annotation
    assert_eq!(first.title, "The Northern Mountain Picture");
    assert_eq!(
        first.url,
        "https://www.pinterest.com/pin/e1_AfqPShzOmdwyy6SSS8rUBzW-bWS8J2PPEz9IA8vrtkSBU7fTjfDsnA/"
    );
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://i.pinimg.com/originals/34/69/25/3469257514f24d6da3be05ac960a4820.jpg")
    );
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://i.pinimg.com/236x/34/69/25/3469257514f24d6da3be05ac960a4820.jpg")
    );
    assert_eq!(image(first).resolution, "1080x1920");
    assert_eq!(image(first).author, "Roloksilz (diemid61)");
    // no title, no annotation: the alt text; the link of the pin
    assert!(results[1]
        .title
        .starts_with("the mountains are covered in snow"));
    assert_eq!(
        results[1].url,
        "https://juniqe.com/p/bergwiese/naezampy?src=pinterest"
    );
    assert_eq!(results[2].title, "Beautiful Mountain");

    let mut search = ctx("mountain", 2);
    search.params.insert("bookmark".into(), "Y2JV".into());
    let request = engine.request(&search, &[]);
    let data = request.url.split_once("?data=").unwrap().1;
    let data = percent_decode(data);
    assert_eq!(
        data,
        r#"{"options": {"query": "mountain", "bookmarks": ["Y2JV"]}, "context": {}}"#
    );
    assert_eq!(
        header(&request, "X-Pinterest-PWS-Handler"),
        Some("www/ideas.js")
    );
}

fn percent_decode(text: &str) -> String {
    url::form_urlencoded::parse(format!("x={text}").as_bytes())
        .next()
        .unwrap()
        .1
        .into_owned()
}

#[tokio::test]
async fn pinterest_returns_the_next_page_bookmark() {
    let engine = engine("pinterest", "pinterest", "");
    let body = fixture("pinterest/search.json");
    let data: serde_json::Value = serde_json::from_str(&body).unwrap();
    let client = HttpClient::mocked(move |_| (200, body.clone()));
    let search = SearchContext {
        http: Arc::new(client),
        ..ctx("mountain", 1)
    };
    let response = engine.search(&search).await.unwrap();
    assert_eq!(
        response.engine_data["bookmark"],
        data["resource_response"]["bookmark"].as_str().unwrap()
    );
    assert_eq!(response.results.len(), 4);
}

#[test]
fn shopify_stock() {
    let engine = engine("shopify stock", "shopify_stock", "");
    let results = parse(&engine, "shopify_stock/search.html", "mountain");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://www.shopify.com/stock-photos/photos/young-mountain-goat-perched-atop-rocky-hillside?q=mountain"
    );
    assert_eq!(
        first.title,
        "Young Mountain Goat Perched Atop Rocky Hillside"
    );
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://www.shopify.com/stock-photos/photos/young-mountain-goat-perched-atop-rocky-hillside/download?quality=premium")
    );
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://burst.shopifycdn.com/photos/young-mountain-goat-perched-atop-rocky-hillside.jpg?width=1000&format=pjpg&exif=0&iptc=0")
    );

    let request = engine.request(&ctx("snow mountain", 2), &[]);
    assert_eq!(
        request.url,
        "https://www.shopify.com/stock-photos/photos/search?q=snow+mountain&page=2"
    );
}

#[test]
fn stocksnap() {
    let engine = engine("stocksnap", "stocksnap", "");
    let results = parse(&engine, "stocksnap/search.json", "mountain");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.url, "https://stocksnap.io/photo/nature-H2FQ4PR7IA");
    assert!(first.title.starts_with("nature, landscape, mountain"));
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://cdn.stocksnap.io/img-thumbs/960w/H2FQ4PR7IA.jpg")
    );
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://cdn.stocksnap.io/img-thumbs/280h/H2FQ4PR7IA.jpg")
    );
    assert_eq!(image(first).img_format, "JPEG");
    assert_eq!(image(first).resolution, "3840x5760");

    let request = engine.request(&ctx("mountain", 2), &[]);
    assert_eq!(
        request.url,
        "https://stocksnap.io/api/search-photos/mountain/relevance/desc/2"
    );
}

#[test]
fn unsplash() {
    let engine = engine("unsplash", "unsplash", "");
    let results = parse(&engine, "unsplash/search.json", "mountain");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://unsplash.com/photos/a-lake-surrounded-by-trees-with-mountains-in-the-background-7VotVatHM7Q"
    );
    assert_eq!(
        first.title,
        "a lake surrounded by trees with mountains in the background"
    );
    // without the tracking parameter
    let thumbnail = first.thumbnail.as_deref().unwrap();
    assert!(thumbnail.starts_with("https://plus.unsplash.com/premium_photo-1673240367277"));
    assert!(!thumbnail.contains("ixid") && thumbnail.contains("w=200"));
    assert!(!first.img_src.as_deref().unwrap().contains("ixid"));

    let search = ctx("snow mountain", 2);
    let request = engine.request(&search, &[]);
    assert_eq!(
        request.url,
        "https://unsplash.com/napi/search/photos?query=snow+mountain&page=2&per_page=20"
    );
    assert_eq!(
        header(&request, "User-Agent"),
        Some(search.http.searxng_useragent())
    );
}

#[test]
fn google_cse() {
    let token = cse_token(&fixture("google_cse/cse.js")).unwrap();
    assert_eq!(
        token,
        [
            "AGPd2kUs3OJWMA2ZYIyyfcQsnSpD:1796522558512",
            "dc6f600a0d4404e5",
            "cc,apo"
        ]
    );

    let web = engine("google cse", "google_cse", "");
    let results = parse(&web, "google_cse/web.js", "rust language");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].url, "https://rust-lang.org/");
    assert_eq!(results[0].title, "Rust Programming Language");
    assert!(results[0]
        .content
        .starts_with("Rust has great documentation"));
    assert!(matches!(results[0].kind, ResultKind::Default));
    assert!(results[0]
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://encrypted-tbn0.gstatic.com/images?q=tbn:"));

    let images = engine(
        "google cse images",
        "google_cse",
        "categories: [images, web]\ngoogle_categ: image",
    );
    let results = parse(&images, "google_cse/image.js", "rust language");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://medium.com/codex/rust-101-everything-you-need-to-know-about-rust-f3dd0ae99f4c"
    );
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://miro.medium.com/0*Eqqrv9zVpH99X726.png")
    );
    assert_eq!(image(first).resolution, "709x438");
    assert_eq!(image(first).img_format, "png");

    let error = r#"/*O_o*/ _({"error": {"code": 429, "message": "Rate limit"}});"#;
    assert!(web.parse(error, "q").is_err());

    // page 2, a week, German (Germany), moderate safe search
    let mut search = ctx2("rust", TimeRange::Week);
    search.language = "de-DE".into();
    search.safesearch = SafeSearch::Moderate;
    let request = images.request(&search, &token);
    let end = jiff::Timestamp::now();
    let start = end - jiff::SignedDuration::from_hours(7 * 24);
    assert_eq!(
        request.url,
        format!(
            "https://cse.google.com/cse/element/v1?rsz=filtered_cse&num=20&hl=de&cselibv=dc6f600a0d4404e5\
             &cx=partner-pub-8993703457585266%3A4862972284&q=rust&safe=medium\
             &cse_tok=AGPd2kUs3OJWMA2ZYIyyfcQsnSpD%3A1796522558512&callback=_&rurl=&searchtype=image\
             &sort=date%3Ar%3A{}%3A{}&gl=DE&exp=cc%2Capo&start=20",
            start.strftime("%Y%m%d"),
            end.strftime("%Y%m%d")
        )
    );
    assert_eq!(header(&request, "Referer"), Some("https://cse.google.com/"));
    // all languages: the `all_locale` of the traits (like upstream), no country
    let request = web.request(&ctx("rust", 1), &token);
    assert!(request.url.contains("&hl=ZZ&") && !request.url.contains("&gl="));
    assert!(request.url.contains("&searchtype=&") && !request.url.contains("&start="));

    let wrong = serde_yaml::from_str("name: x\nengine: google_cse\ngoogle_categ: news").unwrap();
    assert!(Images::new("google_cse", wrong).unwrap().is_err());
}

#[test]
fn flickr_noapi() {
    let engine = engine("flickr", "flickr_noapi", "");
    let results = parse(&engine, "flickr_noapi/search.html", "mountain");
    // the legend entry of another length is left out
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://www.flickr.com/photos/14738242@N00/120921019"
    );
    assert_eq!(first.title, "Mountains");
    // the largest size, the `n` size as preview, both with https
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://live.staticflickr.com/36/120921019_b04fc90ca4_c.jpg")
    );
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://live.staticflickr.com/36/120921019_b04fc90ca4_n.jpg")
    );
    assert_eq!(image(first).resolution, "800x600");
    assert_eq!(image(first).source, "Jonas B @ Flickr");
    assert_eq!(image(first).author, "Jonas Bengtsson");
    assert!(engine
        .parse("<html>no model</html>", "q")
        .unwrap()
        .is_empty());

    let request = engine.request(&ctx2("snow mountain", TimeRange::Day), &[]);
    let (url, range) = request.url.split_once("&min_upload_date=").unwrap();
    assert_eq!(
        url,
        "https://www.flickr.com/search?text=snow+mountain&page=2"
    );
    let (min, max) = range.split_once("&max_upload_date=").unwrap();
    let (min, max): (i64, i64) = (min.parse().unwrap(), max.parse().unwrap());
    assert_eq!(max - min, 86400);
}

#[test]
fn artic() {
    let engine = engine("artic", "artic", "");
    let results = parse(&engine, "artic/search.json", "monet");
    // the artwork without an image is left out
    assert_eq!(results.len(), 1);
    let first = &results[0];
    assert_eq!(first.url, "https://artic.edu/artworks/16568");
    assert_eq!(
        first.title,
        "Water Lilies (1906) // Claude Monet French, 1840-1926"
    );
    assert_eq!(
        first.content,
        "Oil on canvas // 89.9 × 94.1 cm (35 3/8 × 37 1/16 in.)"
    );
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://www.artic.edu/iiif/2/3c27b499-af56-f0d5-93b5-a7f2f1ad5813/full/843,/0/default.jpg")
    );
    assert_eq!(image(first).author, "Claude Monet");

    let request = engine.request(&ctx("monet", 2), &[]);
    assert_eq!(
        request.url,
        "https://api.artic.edu/api/v1/artworks/search?q=monet&page=2\
         &fields=id%2Ctitle%2Cartist_display%2Cmedium_display%2Cimage_id%2Cdate_display%2Cdimensions%2Cartist_titles&limit=20"
    );
}

#[test]
fn artstation() {
    let engine = engine("artstation", "artstation", "categories: images");
    let results = parse(&engine, "artstation/search.json", "dragon");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.title, "Hearthstone - Descent of Dragons");
    assert_eq!(first.url, "https://www.artstation.com/artwork/Vy0deg");
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://cdnb.artstation.com/p/assets/images/images/049/730/725/large/laurel-d-austin-hs-descentofdragons-01.jpg?1653356105")
    );
    assert!(first
        .thumbnail
        .as_deref()
        .unwrap()
        .contains("/smaller_square/"));
    assert_eq!(image(first).author, "tully (Laurel D Austin)");

    let request = engine.request(&ctx("dragon", 2), &["public".into()]);
    assert_eq!(
        request.url,
        "https://www.artstation.com/api/v2/search/projects.json"
    );
    let body: serde_json::Value = serde_json::from_str(request.json.as_deref().unwrap()).unwrap();
    assert_eq!(
        body,
        serde_json::json!({"query": "dragon", "page": 2, "per_page": 20, "sorting": "relevance", "pro_first": 1})
    );
    assert_eq!(header(&request, "PUBLIC-CSRF-TOKEN"), Some("public"));
}

#[test]
fn imgur() {
    let engine = engine("imgur", "imgur", "");
    let results = parse(&engine, "imgur/search.html", "cat");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.url, "https://imgur.com/gallery/UXCBWlW");
    assert_eq!(first.title, "Introducing the carpet shark");
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://i.imgur.com/UXCBWlWb.jpg")
    );
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://i.imgur.com/UXCBWlW.jpg")
    );

    let request = engine.request(&ctx2("cat", TimeRange::Month), &[]);
    assert_eq!(
        request.url,
        "https://imgur.com/search/score/month?q=cat&qs=thumbs&p=1"
    );
    let request = engine.request(&ctx("cat", 1), &[]);
    assert_eq!(
        request.url,
        "https://imgur.com/search/score/all?q=cat&qs=thumbs&p=0"
    );
}

#[test]
fn ipernity() {
    let engine = engine("ipernity", "ipernity", "");
    let results = parse(&engine, "ipernity/search.html", "mountain");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.url, "https://www.ipernity.com/doc/2218680/50847208");
    assert_eq!(first.title, "Dachstein Mountains");
    assert!(first.content.starts_with("The Dachstein Mountains"));
    assert_eq!(first.published_date.as_deref(), Some("2021-07-01T07:08:07"));
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://cdn.ipernity.com/200/72/08/50847208.de4bce15.640.jpg?r2")
    );
    assert_eq!(image(first).resolution, "1920x1280");
    assert_eq!(results[1].title, "Table Mountain");

    let request = engine.request(&ctx("snow mountain", 2), &[]);
    assert_eq!(
        request.url,
        "https://www.ipernity.com/search/photo/@/page:2:10?q=snow+mountain"
    );
}

#[test]
fn giphy() {
    let engine = engine("giphy", "giphy", "");
    let results = parse(&engine, "giphy/search.json", "cat");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.url, "https://giphy.com/gifs/cat-funny-abc123");
    assert_eq!(first.title, "Funny Cat GIF");
    assert_eq!(first.content, "cat, funny");
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://media.giphy.com/media/abc123/giphy-downsized.gif")
    );
    let fields = image(first);
    assert_eq!(fields.resolution, "480x270");
    assert_eq!(fields.img_format, "GIF");
    assert_eq!(fields.filesize, "1.50 MB");
    assert_eq!(fields.source, "tumblr.com");
    // no downsized image: the original
    assert_eq!(results[1].thumbnail, results[1].img_src);

    let request = engine.request(&ctx("cat", 2), &["key".into()]);
    assert_eq!(
        request.url,
        "https://api.giphy.com/v1/gifs/search?q=cat&api_key=key&limit=15&offset=15&type=gifs"
    );
    let stickers = self::engine("giphy stickers", "giphy", "giphy_categ: stickers");
    assert!(stickers
        .request(&ctx("cat", 1), &[])
        .url
        .starts_with("https://api.giphy.com/v1/stickers/search?"));
}

#[test]
fn pixabay() {
    let engine = engine("pixabay images", "pixabay", "pixabay_type: images");
    let results = parse(&engine, "pixabay/images.json", "mountain");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://pixabay.com/photos/machhapuchhre-fishtail-10489623/"
    );
    assert_eq!(first.title, "Machhapuchhre, Fishtail");
    assert_eq!(
        first.thumbnail.as_deref(),
        Some(
            "https://cdn.pixabay.com/photo/2026/09/24/01/07/yaomuyu-machhapuchhre-10489623_640.jpg"
        )
    );
    // the largest image, not the relative download link
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://cdn.pixabay.com/photo/2026/09/24/01/07/yaomuyu-machhapuchhre-10489623_1280.jpg")
    );
    // a redirect: no results
    assert!(engine.parse("<html></html>", "q").unwrap().is_empty());

    let videos = self::engine("pixabay videos", "pixabay", "pixabay_type: videos");
    let results = parse(&videos, "pixabay/videos.json", "mountain");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://pixabay.com/videos/mountain-sunrise-nepal-mardi-153821/"
    );
    assert_eq!(first.category, "videos");
    assert_eq!(first.published_date.as_deref(), Some("2026-12-06T01:27:55"));
    assert_eq!(
        first.iframe_src.as_deref(),
        Some("https://cdn.pixabay.com/video/2023/03/08/153821-806526710_tiny.mp4")
    );
    match &first.kind {
        ResultKind::Video(video) => assert_eq!(video.length, "0:25"),
        other => panic!("not a video: {other:?}"),
    }

    let mut search = ctx2("snow mountain", TimeRange::Year);
    search.safesearch = SafeSearch::Strict;
    let request = videos.request(&search, &[]);
    assert_eq!(
        request.url,
        "https://pixabay.com/videos/search/snow+mountain/?pagi=2&date=1y"
    );
    assert_eq!(header(&request, "Cookie"), Some("g_rated=1"));
    assert!(header(&request, "User-Agent")
        .unwrap()
        .ends_with(" Pixabay"));
}

#[test]
fn findthatmeme() {
    let engine = engine("findthatmeme", "findthatmeme", "");
    let results = parse(&engine, "findthatmeme/search.json", "cat");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://ifunny.co/picture/v-me-when-i-see-a-cat-cat-cat-cat-814ojlGP3"
    );
    assert_eq!(first.title, "IFUNNY");
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://s3.thehackerblog.com/findthatmeme/61111d50-ff38-4838-9511-bae0ae3a3021.jpeg")
    );
    assert_eq!(image(first).filesize, "84.84 KB");
    assert_eq!(first.published_date.as_deref(), Some("2022-09-13"));
    // a video: its preview
    assert_eq!(
        results[2].img_src.as_deref(),
        Some("https://s3.thehackerblog.com/findthatmeme/thumb/98ebe9fd-3b36-454c-af61-c8af7fbd9fe5.png")
    );

    let request = engine.request(&ctx("cat", 2), &[]);
    assert_eq!(request.url, "https://findthatmeme.com/api/v1/search");
    let body: serde_json::Value = serde_json::from_str(request.json.as_deref().unwrap()).unwrap();
    assert_eq!(body, serde_json::json!({"search": "cat", "offset": 50}));
}

#[test]
fn frinkiac() {
    let engine = engine("frinkiac", "frinkiac", "");
    let results = parse(&engine, "frinkiac/search.json", "doh");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://frinkiac.com/?p=caption&e=S20E11&t=204329"
    );
    assert_eq!(first.title, "S20E11");
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://frinkiac.com/img/S20E11/204329/medium.jpg")
    );
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://frinkiac.com/img/S20E11/204329.jpg")
    );

    let request = engine.request(&ctx("d'oh", 1), &[]);
    assert_eq!(request.url, "https://frinkiac.com/api/search?q=d%27oh");
}

#[test]
fn flaticon() {
    let engine = engine("flaticon", "flaticon", "");
    let results = parse(&engine, "flaticon/search.json", "home");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.url, "https://www.flaticon.com/free-icon/home_1946488");
    assert_eq!(first.title, "Home");
    assert_eq!(first.content, "home, house");
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://cdn-icons-png.flaticon.com/512/1946/1946488.png")
    );
    assert_eq!(image(first).img_format, "PNG");
    assert_eq!(image(first).author, "Freepik");
    // escaped slashes
    assert_eq!(
        results[1].url,
        "https://www.flaticon.com/free-icon/house_25694"
    );

    let request = engine.request(&ctx("home page", 2), &[]);
    assert_eq!(
        request.url,
        "https://www.flaticon.com/ajax/search/2?word=home+page"
    );
    assert_eq!(
        header(&request, "Referer"),
        Some("https://www.flaticon.com/search?word=home%20page")
    );
}

#[test]
fn iconify() {
    let engine = engine("iconify", "iconify", "");
    let results = parse(&engine, "iconify/search.json", "home");
    assert_eq!(results.len(), 5);
    assert_eq!(
        results[0].url,
        "https://api.iconify.design/material-symbols/home.svg"
    );
    assert_eq!(results[0].title, "home");
    assert_eq!(results[0].img_src.as_deref(), Some(results[0].url.as_str()));

    let request = engine.request(&ctx("home", 2), &[]);
    assert_eq!(
        request.url,
        "https://api.iconify.design/search?query=home&start=20&limit=20"
    );
}

#[test]
fn lucide() {
    let engine = engine("lucide", "lucide", "");
    let results = parse(&engine, "lucide/tags.json", "Home");
    let names: Vec<&str> = results.iter().map(|result| result.title.as_str()).collect();
    assert_eq!(names, ["birdhouse", "house", "house-arrow-left"]);
    let house = &results[1];
    assert_eq!(
        house.url,
        "https://cdn.jsdelivr.net/npm/lucide-static/icons/house.svg"
    );
    assert!(house.content.starts_with("home, living, building"));
    assert_eq!(image(house).img_format, "SVG");

    let request = engine.request(&ctx("home", 1), &[]);
    assert_eq!(
        request.url,
        "https://cdn.jsdelivr.net/npm/lucide-static/tags.json"
    );
}

#[test]
fn material_icons() {
    let engine = engine("material icons", "material_icons", "");
    let request = engine.request(&ctx("home", 1), &[]);
    assert_eq!(
        request.url,
        "https://fonts.google.com/metadata/icons?key=material_symbols&incomplete=true"
    );
    let results = parse(&engine, "material_icons/icons.json", "home");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.title, "Addhome");
    assert_eq!(
        first.url,
        "https://fonts.google.com/icons?icon.query=add_home&selected=Material+Symbols+Outlined:add_home:FILL@00;wght@400;GRAD@0;opsz@24"
    );
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://fonts.gstatic.com/s/i/short-term/release/materialsymbolsoutlined/add_home/default/24px.svg")
    );
    assert!(first.content.starts_with("Accommodation, Add, Append"));
    assert!(first.content.ends_with(", Urban / Maps"));
    // "filled": the filled icon
    let filled = parse(&engine, "material_icons/icons.json", "filled home");
    assert_eq!(filled.len(), 3);
    assert!(filled[0]
        .img_src
        .as_deref()
        .unwrap()
        .ends_with("/add_home/fill1/24px.svg"));
    assert!(filled[0].url.contains(":FILL@01;"));
}

#[test]
fn uxwing() {
    let engine = engine("uxwing", "uxwing", "");
    let results = parse(&engine, "uxwing/search.html", "home");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    assert_eq!(first.url, "https://uxwing.com/home-icon/");
    assert_eq!(first.title, "Home Icon");
    assert_eq!(
        first.img_src.as_deref(),
        Some("https://uxwing.com/wp-content/themes/uxwing/download/buildings-architecture-real-estate/home-icon.svg")
    );
    assert_eq!(
        first.content,
        "Buildings Architecture Real Estate, Building Icons, Menu Icons, Solid Icons"
    );

    let request = engine.request(&ctx("home page", 1), &[]);
    assert_eq!(request.url, "https://uxwing.com/?s=home+page");
}

#[test]
fn selfhst() {
    let engine = engine("selfhst icons", "selfhst", "");
    let results = parse(&engine, "selfhst/index.json", "jelly");
    assert_eq!(results.len(), 3);
    let first = &results[0];
    // no SVG: the PNG
    assert_eq!(
        first.url,
        "https://cdn.jsdelivr.net/gh/selfhst/icons/png/jellystat.png"
    );
    assert_eq!(first.title, "Jellystat");
    assert_eq!(image(first).img_format, "png");
    assert_eq!(first.published_date.as_deref(), Some("2024-08-23T15:31:09"));
    assert_eq!(
        results[1].img_src.as_deref(),
        Some("https://cdn.jsdelivr.net/gh/selfhst/icons/svg/jellyseerr.svg")
    );

    let request = engine.request(&ctx("jelly", 1), &[]);
    assert_eq!(
        request.url,
        "https://cdn.jsdelivr.net/gh/selfhst/icons/index.json"
    );
}

#[test]
fn devicons() {
    let engine = engine("devicons", "devicons", "");
    let results = parse(&engine, "devicons/devicon.json", "rust");
    // one result per SVG version
    assert_eq!(results.len(), 2);
    assert_eq!(
        results[0].url,
        "https://cdn.jsdelivr.net/gh/devicons/devicon@latest/icons/rust/rust-original.svg"
    );
    assert_eq!(results[0].title, "rust");
    assert_eq!(results[0].content, "Base color: #000");
    assert!(results[1].url.ends_with("/rust-line.svg"));
    // the alternative names count
    assert_eq!(parse(&engine, "devicons/devicon.json", "golang").len(), 4);

    let request = engine.request(&ctx("rust", 1), &[]);
    assert_eq!(
        request.url,
        "https://cdn.jsdelivr.net/gh/devicons/devicon@latest/devicon.json"
    );
}

#[test]
fn magnific() {
    let engine = engine("magnific", "magnific", "");
    let results = parse(&engine, "magnific/search.json", "mountain");
    assert_eq!(results.len(), 1);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://www.magnific.com/free-photo/mountain-landscape-dawn_123.htm"
    );
    assert_eq!(first.title, "Mountain landscape at dawn");
    assert_eq!(first.img_src, first.thumbnail);
    assert_eq!(image(first).resolution, "626x417");

    // the bot check: the sum of the numbers of the first script
    let (verify, pow) = magnific_challenge(&fixture("magnific/challenge.html")).unwrap();
    assert_eq!(verify, "AAQAAAAJ_token");
    assert_eq!(pow, 1789729970 + 1947 + 43160);

    let request = engine.request(&ctx("mountain", 2), &[]);
    assert_eq!(
        request.url,
        "https://www.magnific.com/api/regular/search?term=mountain\
         &filters%5Bai-generated%5D%5Bexcluded%5D=1&page=2&locale=en&filters%5Blicense%5D=free"
    );
    assert_eq!(
        header(&request, "Referer"),
        Some("https://www.magnific.com/search")
    );
}

#[test]
fn emojipedia() {
    let engine = engine("emojipedia", "emojipedia", "");
    let results = parse(&engine, "emojipedia/search.html", "smile");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].url, "https://emojipedia.org/cat-with-wry-smile");
    assert_eq!(results[0].title, "😼 Cat with Wry Smile");
    assert!(matches!(results[0].kind, ResultKind::Default));

    let request = engine.request(&ctx("smile", 1), &[]);
    assert_eq!(request.url, "https://emojipedia.org/search?q=smile");
}

#[test]
fn the_registry_loads_the_image_engines_with_their_capabilities() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../sxn-core/tests/fixtures/upstream_settings.yml"
    );
    let settings = sxn_core::settings::Settings::from_file(std::path::Path::new(path)).unwrap();
    let registry = sxn_engines::EngineRegistry::from_settings(&settings);
    for name in [
        "500px",
        "1x",
        "pexels",
        "picjumbo",
        "pinterest",
        "shopify stock",
        "stocksnap",
        "unsplash",
        "google cse",
        "google cse images",
        "flickr",
        "pixabay videos",
        "material icons",
        "emojipedia",
    ] {
        assert!(registry.get(name).is_some(), "{name} is not loaded");
    }
    let cse = registry.capabilities("google cse");
    assert!(cse.paging && cse.time_range_support && cse.safesearch);
    assert_eq!(cse.max_page, 5);
    assert!(registry.capabilities("pexels").time_range_support);
    assert!(!registry.capabilities("1x").paging);
    assert!(registry.capabilities("pixabay images").safesearch);
}
