//! The audio and video engines (`fam_av`): the requests they build and the
//! results they read from saved answers (`tests/fixtures/<engine>/`).

use std::sync::Arc;

use sxn_core::engine::{EngineError, SearchContext};
use sxn_core::http::HttpClient;
use sxn_core::model::{ResultKind, SafeSearch, SearchResult, TimeRange, Video};
use sxn_core::settings::EngineSettings;
use sxn_engines::fam_av::{soundcloud_client_id_of, AvEngine, Request};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// The engine of a module, named like upstream (the traits follow the name).
fn engine(name: &str, module: &str) -> AvEngine {
    engine_with(&format!("name: {name}\nengine: {module}"))
}

fn engine_with(yaml: &str) -> AvEngine {
    let settings: EngineSettings = serde_yaml::from_str(yaml).unwrap();
    let module = settings.engine.clone();
    AvEngine::new(&module, settings).unwrap()
}

/// Page 2 of `linux` in a language, with a time range.
fn context(language: &str, time_range: Option<TimeRange>) -> SearchContext {
    SearchContext {
        query: "linux kernel".into(),
        pageno: 2,
        safesearch: SafeSearch::Moderate,
        time_range,
        language: language.into(),
        locale: None,
        http: Arc::new(HttpClient::new(&Default::default()).unwrap()),
        deadline: None,
        params: Default::default(),
        settings: Arc::new(EngineSettings::default()),
    }
}

fn request(engine: &AvEngine, ctx: &SearchContext) -> Request {
    engine.request(ctx, "TOKEN").expect("a request")
}

fn parse(engine: &AvEngine, fixture_name: &str) -> Vec<SearchResult> {
    engine.parse(&fixture(fixture_name)).unwrap()
}

fn video(result: &SearchResult) -> &Video {
    match &result.kind {
        ResultKind::Video(video) => video,
        other => panic!("not a video: {other:?}"),
    }
}

fn metadata(result: &SearchResult, key: &str) -> Option<String> {
    let metadata = result.metadata.as_ref()?;
    let entry = metadata.iter().find(|(name, _)| name == key);
    entry.map(|(_, value)| value.clone())
}

#[test]
fn bing_videos() {
    let engine = engine("bing videos", "bing_videos");
    let url = request(&engine, &context("de-DE", Some(TimeRange::Week))).url;
    assert_eq!(
        url,
        "https://www.bing.com/videos/asyncv2?q=linux+kernel&async=content&first=36&count=35\
         &mkt=de-de&form=VRFLTR&qft=+filterui%3Avideoage-lt10080"
    );
    // all: no market
    let url = request(&engine, &context("all", None)).url;
    assert!(!url.contains("mkt="), "{url}");

    let results = parse(&engine, "bing_videos/search.html");
    assert_eq!(results.len(), 10);
    let first = &results[0];
    assert_eq!(first.url, "https://www.youtube.com/watch?v=3nnTl_SWtNs");
    assert_eq!(
        first.title,
        "Linux Full Course 2027 | Complete Tutorial for Beginners to Advanced"
    );
    assert_eq!(
        first.content,
        "22 views - 1 day ago - YouTube - Network Kings"
    );
    assert_eq!(video(first).length, "7:49:51");
    assert_eq!(metadata(first, "duration").as_deref(), Some("7:49:51"));
    assert!(first
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://th.bing.com/th?id=OVF."));
    assert_eq!(first.category, "videos");
}

#[test]
fn google_videos() {
    let engine = engine("google videos", "google_videos");
    let url = request(&engine, &context("de-DE", Some(TimeRange::Month))).url;
    assert_eq!(
        url,
        "https://www.google.com/search?q=linux+kernel&sca_esv=1&hl=de&ie=utf8&oe=utf8&tbm=vid\
         &start=10&tbs=qdr%3Am&safe=medium&adtest=on&adtest-useragent=SAMSUNG-GT-S5230\
         &adtest=preview"
    );

    let results = parse(&engine, "google_videos/search.html");
    assert_eq!(results.len(), 2);
    assert_eq!(
        results[0].url,
        "https://www.youtube.com/watch?v=rrB13utjYV4"
    );
    assert_eq!(results[0].title, "Linux in 100 Seconds");
    // the first span that is a duration
    assert_eq!(video(&results[0]).length, "2:23");
    assert!(results[0].thumbnail.is_some());
    assert_eq!(results[1].url, "https://www.dailymotion.com/video/x8abc");
    assert_eq!(video(&results[1]).length, "1:02:03");
    // the "sorry" page
    let sorry = r#"<html><a href="https://www.google.com/sorry/index?continue=x">sorry</a></html>"#;
    assert!(matches!(engine.parse(sorry), Err(EngineError::Captcha)));
}

#[test]
fn dailymotion() {
    let engine = engine("dailymotion", "dailymotion");
    let url = request(&engine, &context("de-DE", Some(TimeRange::Day))).url;
    assert!(url.starts_with(
        "https://api.dailymotion.com/videos?search=linux+kernel&family_filter=true\
         &thumbnail_ratio=original&languages=de&page=2&password_protected=false&private=false\
         &sort=relevance&limit=10&fields=allow_embed%2Cdescription%2Ctitle%2Ccreated_time\
         %2Cduration%2Curl%2Cthumbnail_360_url%2Cid&is_created_for_kids=true\
         &localization=de_DE&country=DE&created_after="
    ));
    // a language without a region: no localization
    let url = request(&engine, &context("fr", None)).url;
    assert!(url.contains("&languages=fr&") && !url.contains("localization"));
    let mut empty = context("en", None);
    empty.query.clear();
    assert!(engine.request(&empty, "").is_none());

    let results = parse(&engine, "dailymotion/search.json");
    assert_eq!(results.len(), 10);
    let first = &results[0];
    assert_eq!(first.url, "https://www.dailymotion.com/video/x1jogzy");
    assert!(first.title.starts_with("How to Download Puppy Linux?"));
    assert!(first.content.ends_with("..."));
    assert_eq!(video(first).length, "4:56");
    assert_eq!(first.published_date.as_deref(), Some("2014-03-25T16:12:18"));
    assert_eq!(
        first.iframe_src.as_deref(),
        Some("https://www.dailymotion.com/embed/video/x1jogzy")
    );
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://s2.dmcdn.net/v/5amCE1gypmXsalCAX/x360")
    );
    let error = r#"{"error": {"code": 400, "message": "invalid field"}}"#;
    assert!(matches!(engine.parse(error), Err(EngineError::Other(m)) if m == "invalid field"));
}

#[test]
fn vimeo() {
    let engine = engine("vimeo", "vimeo");
    let request = request(&engine, &context("en", None));
    assert_eq!(
        request.url,
        "https://api.vimeo.com/search?filter_type=clip&query=linux+kernel&page=2&per_page=20"
    );
    assert!(request
        .headers
        .contains(&("authorization", "jwt TOKEN".to_string())));

    let results = parse(&engine, "vimeo/search.json");
    assert_eq!(results.len(), 5);
    let first = &results[0];
    assert_eq!(first.url, "https://vimeo.com/1082955344");
    assert_eq!(first.title, "IBM | Linux");
    assert_eq!(video(first).author, "Tendril");
    assert_eq!(video(first).length, "0:35");
    assert_eq!(
        first.published_date.as_deref(),
        Some("2025-05-09T17:24:05+00:00")
    );
    assert_eq!(
        first.iframe_src.as_deref(),
        Some("https://player.vimeo.com/video/1082955344")
    );
}

#[test]
fn sepiasearch_and_peertube() {
    let sepia = engine("sepiasearch", "sepiasearch");
    let url = request(&sepia, &context("fr-FR", Some(TimeRange::Day))).url;
    let today = jiff::tz::TimeZone::UTC
        .to_datetime(jiff::Timestamp::now())
        .date()
        .strftime("%Y-%m-%d");
    assert_eq!(
        url,
        format!(
            "https://sepiasearch.org/api/v1/search/videos?search=linux+kernel&start=10&count=10\
             &sort=-match&nsfw=false&languageOneOf[]=fr&boostLanguages[]=fr&startDate={today}"
        )
    );
    let peertube =
        engine_with("name: peertube\nengine: peertube\nbase_url: https://tube.example.org/");
    let url = request(&peertube, &context("all", None)).url;
    assert_eq!(
        url,
        "https://tube.example.org/api/v1/search/videos?search=linux+kernel&resultType=videos\
         &start=10&count=10&sort=-match&nsfw=false"
    );

    let results = parse(&sepia, "sepiasearch/search.json");
    assert_eq!(results.len(), 6);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://spectra.video/videos/watch/da5463ca-fbc7-4311-948a-356594d5c70a"
    );
    assert_eq!(
        first.title,
        "Installing Linux Doesn't Need to Change. The Experience Does."
    );
    assert_eq!(video(first).length, "10:39");
    assert_eq!(video(first).views, "1K");
    assert_eq!(video(first).author, "Trafotin");
    // upstream's metadata: the channel and the tags
    assert_eq!(
        metadata(first, "channel").as_deref(),
        Some("Trafotin | trafotin@spectra.video")
    );
    assert_eq!(metadata(first, "tags").as_deref(), Some("linux"));
    assert_eq!(
        metadata(&results[4], "tags").as_deref(),
        Some("LPI, Linux Essentials")
    );
    assert_eq!(
        first.iframe_src.as_deref(),
        Some("https://spectra.video/videos/embed/sXGnj113k5GYzdzzYmr4cY")
    );
    assert!(first.content.starts_with("People online complain"));

    let results = parse(&peertube, "peertube/search.json");
    assert_eq!(results.len(), 6);
    assert_eq!(results[0].title, "Q&A: Linux on MacBook Neo Could Be Huge");
    // an instance sends the paths of its player and thumbnail
    assert_eq!(
        results[0].iframe_src.as_deref(),
        Some("https://tube.example.org/videos/embed/2ksEX3iheeXbXkDvkRt6Fn")
    );
    assert_eq!(
        results[0].thumbnail.as_deref(),
        Some("https://tube.example.org/lazy-static/thumbnails/0adb51e2-4374-46b1-8461-5bc86d28ed6e.jpg")
    );
}

#[test]
fn bandcamp() {
    let engine = engine("bandcamp", "bandcamp");
    let url = request(&engine, &context("en", None)).url;
    assert_eq!(url, "https://bandcamp.com/search?q=linux+kernel&page=2");

    let results = parse(&engine, "bandcamp/search.html");
    assert_eq!(results.len(), 3);
    let album = &results[0];
    assert_eq!(album.url, "https://tuxband.bandcamp.com/album/kernel-panic");
    assert_eq!(album.title, "Kernel Panic");
    assert_eq!(album.content, "by Tux Band");
    assert_eq!(album.published_date.as_deref(), Some("2020-03-12"));
    assert_eq!(
        album.thumbnail.as_deref(),
        Some("https://f4.bcbits.com/img/a1234567_7.jpg")
    );
    assert_eq!(
        album.iframe_src.as_deref(),
        Some("https://bandcamp.com/EmbeddedPlayer/album=1234567/size=large/bgcol=000/linkcol=fff/artwork=small")
    );
    assert_eq!(album.category, "music");
    assert_eq!(results[1].published_date.as_deref(), Some("2021-01-01"));
    assert!(results[1]
        .iframe_src
        .as_deref()
        .unwrap()
        .contains("/track=7654321/"));
    // an artist has no player
    assert_eq!(results[2].iframe_src, None);
    // bandcamp's javascript challenge
    let challenge = fixture("bandcamp/challenge.html");
    assert!(matches!(
        engine.parse(&challenge),
        Err(EngineError::Captcha)
    ));
}

#[test]
fn genius() {
    let engine = engine("genius", "genius");
    let url = request(&engine, &context("en", None)).url;
    assert_eq!(
        url,
        "https://genius.com/api/search/multi?q=linux+kernel&page=2&per_page=5"
    );

    let results = parse(&engine, "genius/search.json");
    // top hits, songs, lyrics, artists and albums (not the videos, articles, users)
    assert_eq!(results.len(), 23);
    let artist = &results[0];
    assert_eq!(artist.url, "https://genius.com/artists/Linux");
    assert_eq!(artist.title, "Linux");
    let song = &results[1];
    assert_eq!(
        song.title,
        "Steve Jobs vs Bill Gates by Epic Rap Battles of History (Ft. EpicLLOYD & Nice Peter)"
    );
    assert!(song.content.contains("I'm on Linux"));
    assert_eq!(
        song.iframe_src.as_deref(),
        Some("https://genius.com/songs/77929/apple_music_player")
    );
    assert!(song.published_date.is_some());
    let album = results
        .iter()
        .find(|r| r.url == "https://genius.com/albums/Linux/Everybody-hates-linux")
        .unwrap();
    assert_eq!(
        album.content,
        "2016 / Everybody Hates Linux (artist: Linux)"
    );
    assert_eq!(album.category, "music");
}

#[test]
fn mixcloud() {
    let engine = engine("mixcloud", "mixcloud");
    let url = request(&engine, &context("en", None)).url;
    assert_eq!(
        url,
        "https://api.mixcloud.com/search/?q=linux+kernel&type=cloudcast&limit=10&offset=10"
    );

    let results = parse(&engine, "mixcloud/search.json");
    assert_eq!(results.len(), 6);
    let second = &results[1];
    assert_eq!(
        second.url,
        "https://www.mixcloud.com/Cnews/cnewsfm-018-linux-a-my/"
    );
    assert_eq!(second.title, "Cnews.fm #018 – Linux a my");
    assert_eq!(second.content, "Cnews");
    assert_eq!(
        second.published_date.as_deref(),
        Some("2014-10-02T15:12:44Z")
    );
    assert_eq!(
        second.iframe_src.as_deref(),
        Some("https://www.mixcloud.com/widget/iframe/?feed=https://www.mixcloud.com/Cnews/cnewsfm-018-linux-a-my/")
    );
}

#[test]
fn soundcloud() {
    let engine = engine("soundcloud", "soundcloud");
    let url = request(&engine, &context("pt-BR", None)).url;
    assert_eq!(
        url,
        "https://api-v2.soundcloud.com/search?q=linux+kernel&offset=10&limit=10&facet=model\
         &client_id=TOKEN&app_locale=pt_BR"
    );
    let script = r#"x={google_client_id:"G",client_application_id:46941,client_id:"EIaYzZ",y:1}"#;
    assert_eq!(soundcloud_client_id_of(script).as_deref(), Some("EIaYzZ"));
    assert_eq!(soundcloud_client_id_of(r#"google_client_id:"G""#), None);

    let results = parse(&engine, "soundcloud/search.json");
    // the tracks and playlists, not the user
    assert_eq!(results.len(), 10);
    let track = &results[1];
    assert_eq!(
        track.url,
        "https://soundcloud.com/onda_andar/linux-champion"
    );
    assert_eq!(track.title, "linux champion [prod. onda andar]");
    assert_eq!(
        track.published_date.as_deref(),
        Some("2025-05-03T12:23:47Z")
    );
    assert_eq!(
        track.iframe_src.as_deref(),
        Some("https://w.soundcloud.com/player/?url=https%3A%2F%2Fapi.soundcloud.com%2Ftracks%2Fsoundcloud%253Atracks%253A2089363383")
    );
    assert!(track.thumbnail.as_deref().unwrap().contains("artworks-"));
    // upstream's length, views and author
    let dado = &results[2];
    assert_eq!(dado.url, "https://soundcloud.com/002-317135656/dado-nado");
    assert_eq!(metadata(dado, "length").as_deref(), Some("4:35"));
    assert_eq!(metadata(dado, "views").as_deref(), Some("140094"));
    assert_eq!(metadata(dado, "author").as_deref(), Some("Linux 666"));
    // a playlist without artwork: the avatar of the user
    assert!(results[0]
        .thumbnail
        .as_deref()
        .unwrap()
        .contains("avatars-"));
}

#[test]
fn radio_browser() {
    let engine = engine("radio browser", "radio_browser");
    let server = "https://de1.api.radio-browser.info";
    let url = engine.request(&context("de-AT", None), server).unwrap().url;
    assert_eq!(
        url,
        "https://de1.api.radio-browser.info/json/stations/search?name=linux+kernel&order=votes\
         &offset=10&limit=10&hidebroken=true&reverse=true"
    );
    let filtered = engine_with(
        "name: radio browser\nengine: radio_browser\nstation_filters: [language, countrycode]",
    );
    let url = filtered
        .request(&context("de-AT", None), server)
        .unwrap()
        .url;
    assert!(url.ends_with("&language=german&countrycode=AT"), "{url}");

    let results = parse(&engine, "radio_browser/search.json");
    assert_eq!(results.len(), 10);
    let second = &results[1];
    assert_eq!(second.url, "http://www.977music.com/");
    assert_eq!(second.title, ".977 Smooth Jazz");
    assert_eq!(
        second.content,
        "jazz, smooth jazz | Florida | The United States Of America"
    );
    assert_eq!(
        second.iframe_src.as_deref(),
        Some("https://18063.live.streamtheworld.com/977_SMOOJAZZ_SC")
    );
    assert_eq!(second.thumbnail, None);
    assert_eq!(metadata(second, "codec").as_deref(), Some("MP3"));
    assert_eq!(metadata(second, "bitrate").as_deref(), Some("128"));
    assert_eq!(metadata(second, "clicks").as_deref(), Some("59"));
    assert_eq!(second.category, "music");
}

#[test]
fn odysee() {
    let engine = engine("odysee", "odysee");
    let url = request(&engine, &context("de", Some(TimeRange::Month))).url;
    assert_eq!(
        url,
        "https://lighthouse.odysee.tv/search?s=linux+kernel&size=20&from=20\
         &include=channel%2Cthumbnail_url%2Ctitle%2Cdescription%2Cduration%2Crelease_time\
         &mediaType=video&language=de&time_filter=thismonth"
    );

    let results = parse(&engine, "odysee/search.json");
    assert_eq!(results.len(), 20);
    let second = &results[1];
    assert_eq!(
        second.url,
        "https://odysee.com/managing-processes-on-linux:3eaba2ceee58d11cd44b719e7e74c53e8a5f0c28"
    );
    assert_eq!(second.title, "Managing Processes On Linux");
    assert_eq!(video(second).author, "@AlphaNerd");
    assert_eq!(video(second).length, "14:44");
    assert_eq!(second.published_date.as_deref(), Some("2026-11-21"));
    assert!(second
        .iframe_src
        .as_deref()
        .unwrap()
        .starts_with("https://odysee.com/$/embed/managing-processes-on-linux:"));
}

#[test]
fn rumble() {
    let engine = engine_with("name: rumble\nengine: rumble\nbase_url: https://rumble.com/");
    let url = request(&engine, &context("en", None)).url;
    assert_eq!(url, "https://rumble.com/search/video?q=linux+kernel&page=2");

    let results = parse(&engine, "rumble/search.html");
    assert_eq!(results.len(), 2);
    let first = &results[0];
    assert_eq!(first.url, "https://rumble.com/v4abcd-linux-news.html");
    assert_eq!(first.title, "Linux News of the Week");
    assert_eq!(first.content, "1234 views - 56 rumbles - $1.50");
    assert_eq!(video(first).author, "TechChannel");
    assert_eq!(video(first).length, "12:34");
    assert_eq!(
        first.published_date.as_deref(),
        Some("2026-11-30T12:00:00-04:00")
    );
    assert_eq!(results[1].content, "99 views - 3 rumbles");
}

#[test]
fn bitchute() {
    let engine = engine("bitchute", "bitchute");
    let request = request(&engine, &context("en", None));
    assert_eq!(
        request.url,
        "https://api.bitchute.com/api/beta/search/videos"
    );
    let body: serde_json::Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
    assert_eq!(body["offset"], 20);
    assert_eq!(body["query"], "linux kernel");

    let results = parse(&engine, "bitchute/search.json");
    assert_eq!(results.len(), 20);
    let second = &results[1];
    assert_eq!(second.url, "https://www.bitchute.com/video/6jRGz4wrfJYk");
    assert!(second.title.starts_with("GNUBSD 404"));
    assert_eq!(video(second).length, "11:20");
    assert_eq!(video(second).views, "30");
    assert_eq!(
        second.iframe_src.as_deref(),
        Some("https://www.bitchute.com/embed/6jRGz4wrfJYk")
    );
}

#[test]
fn ccc_media() {
    let engine = engine("media.ccc.de", "ccc_media");
    let url = request(&engine, &context("en", None)).url;
    assert_eq!(
        url,
        "https://api.media.ccc.de/public/events/search?q=linux+kernel&page=2"
    );

    let results = parse(&engine, "ccc_media/search.json");
    assert_eq!(results.len(), 5);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://media.ccc.de/v/clt23-226-linux-router-mit-alpine-linux"
    );
    assert_eq!(first.title, "Linux Router mit Alpine Linux");
    assert_eq!(video(first).length, "59:49");
    // the last mp4 recording wins (upstream)
    assert!(first.iframe_src.as_deref().unwrap().ends_with("_sd.mp4"));
    assert_eq!(
        first.published_date.as_deref(),
        Some("2023-03-11T16:00:00.000+01:00")
    );
}

#[test]
fn bilibili() {
    let engine = engine("bilibili", "bilibili");
    let request = request(&engine, &context("zh", Some(TimeRange::Year)));
    assert!(request.url.starts_with(
        "https://api.bilibili.com/x/web-interface/search/type?__refresh__=true&page=2\
         &page_size=20&single_column=0&keyword=linux+kernel&search_type=video\
         &pubtime_begin_s="
    ));
    assert!(request.url.contains("&pubtime_end_s="));
    let cookie = &request
        .headers
        .iter()
        .find(|(name, _)| *name == "Cookie")
        .unwrap()
        .1;
    assert!(cookie.contains("infoc;"), "{cookie}");

    let results = parse(&engine, "bilibili/search.json");
    assert_eq!(results.len(), 20);
    let second = &results[1];
    assert_eq!(second.url, "http://www.bilibili.com/video/av245360337");
    assert_eq!(second.title, "【小白入门 通俗易懂】韩顺平 一周学会Linux");
    // 1621 minutes
    assert_eq!(video(second).length, "27:01:07");
    assert_eq!(
        second.published_date.as_deref(),
        Some("2020-11-19T11:16:05")
    );
    assert!(results[0]
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://i1.hdslb.com/"));
    assert_eq!(
        second.iframe_src.as_deref(),
        Some("https://player.bilibili.com/player.html?aid=245360337&high_quality=1&autoplay=false&danmaku=0")
    );
    let blocked = r#"{"code":-412,"message":"request was banned","ttl":1}"#;
    assert!(matches!(
        engine.parse(blocked),
        Err(EngineError::AccessDenied)
    ));
}

#[test]
fn niconico() {
    let engine = engine("niconico", "niconico");
    let url = request(&engine, &context("ja", Some(TimeRange::Week))).url;
    let start =
        (jiff::Timestamp::now() - jiff::SignedDuration::from_hours(7 * 24)).strftime("%Y-%m-%d");
    assert_eq!(
        url,
        format!("https://www.nicovideo.jp/search/linux%20kernel?page=2&start={start}")
    );

    let results = parse(&engine, "niconico/search.html");
    assert_eq!(results.len(), 32);
    let first = &results[0];
    assert_eq!(first.url, "https://www.nicovideo.jp/watch/sm47125684");
    assert_eq!(
        first.title,
        "【Mac・Linux】VOICEVOX動画を作りたくて、動画編集ソフトを丸ごと作ったのだ"
    );
    assert_eq!(video(first).length, "5:57");
    assert_eq!(video(first).author, "yutotrd");
    assert_eq!(
        first.iframe_src.as_deref(),
        Some("https://embed.nicovideo.jp/watch/sm47125684")
    );
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://nicovideo.cdn.nimg.jp/thumbnails/47125684/47125684.6509148.M")
    );
}

#[test]
fn acfun() {
    let engine = engine("acfun", "acfun");
    let url = request(&engine, &context("zh", None)).url;
    assert_eq!(
        url,
        "https://www.acfun.cn/search?keyword=linux+kernel&pCursor=2"
    );

    let results = parse(&engine, "acfun/search.html");
    assert_eq!(results.len(), 5);
    let first = &results[0];
    assert_eq!(first.url, "https://www.acfun.cn/v/ac13932811");
    assert_eq!(
        first.title,
        "新版Linux视频教程-Linux操作系统讲解_攻城狮暗器Linux"
    );
    assert_eq!(video(first).length, "18:22");
    assert_eq!(video(first).author, "动力节点教育");
    assert_eq!(first.published_date.as_deref(), Some("2020-03-18"));
    assert!(first.content.starts_with("课程目标"));
    assert_eq!(
        first.iframe_src.as_deref(),
        Some("https://www.acfun.cn/player/ac13932811")
    );
}

#[test]
fn iqiyi() {
    let engine = engine("iqiyi", "iqiyi");
    let url = request(&engine, &context("zh", Some(TimeRange::Week))).url;
    assert_eq!(
        url,
        "https://mesh.if.iqiyi.com/portal/lw/search/homePageV3?key=linux+kernel&pageNum=2\
         &pageSize=25&sitePublishDate=2"
    );
    let url = request(&engine, &context("zh", Some(TimeRange::Year))).url;
    assert!(!url.contains("sitePublishDate"));

    let results = parse(&engine, "iqiyi/search.json");
    assert_eq!(results.len(), 24);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://www.iqiyi.com/v_2d33fx1quo4.html?playertype=immersiveShort"
    );
    assert_eq!(
        first.title,
        "Linux是什么？ #linux #计算机 #操作系统 #程序员 #嵌入式"
    );
    assert_eq!(video(first).length, "3:54");
    assert_eq!(first.published_date.as_deref(), Some("2026-08-06"));
    assert!(matches!(engine.parse("{}"), Err(EngineError::Other(_))));
}

#[test]
fn mediathekviewweb() {
    let engine = engine("mediathekviewweb", "mediathekviewweb");
    let request = request(&engine, &context("de", None));
    assert_eq!(request.url, "https://mediathekviewweb.de/api/query");
    let body: serde_json::Value = serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
    assert_eq!(body["offset"], 10);
    assert_eq!(body["queries"][0]["query"], "linux kernel");

    let results = parse(&engine, "mediathekviewweb/search.json");
    assert_eq!(results.len(), 10);
    let second = &results[1];
    assert_eq!(
        second.url,
        "https://tagesschau-progressive.ard-mcdn.de/video/2026/1205/TV-20261205-1940-1600.webxxl.h264.mp4"
    );
    assert_eq!(
        second.title,
        "tagesschau24: tagesschau in 100 Sekunden (0:01:41)"
    );
    assert_eq!(video(second).length, "1:41");
    assert_eq!(second.iframe_src.as_deref(), Some(second.url.as_str()));
}

#[test]
fn ina() {
    let engine = engine("ina", "ina");
    let url = request(&engine, &context("fr", None)).url;
    assert_eq!(
        url,
        "https://www.ina.fr/ajax/recherche?q=linux+kernel&espace=1&sort=pertinence&order=desc\
         &offset=12&modified=size"
    );

    let results = parse(&engine, "ina/search.html");
    assert_eq!(results.len(), 1);
    let first = &results[0];
    assert_eq!(
        first.url,
        "https://www.ina.fr/ina-eclaire-actu/des-les-annees-70-des-chercheurs-plebiscitaient-l-alimentation-bio"
    );
    assert_eq!(
        first.title,
        "Dès les années 70, des chercheurs plébiscitaient l'alimentation bio"
    );
    assert!(first.content.starts_with("Une étude de chercheurs"));
    assert_eq!(
        first.thumbnail.as_deref(),
        Some("https://cdn-hub.ina.fr/notice/360x270/17d/SXF01008956.jpeg")
    );
    assert!(matches!(first.kind, ResultKind::Video(_)));
}

#[test]
fn deezer() {
    let engine = engine("deezer", "deezer");
    let url = request(&engine, &context("en", None)).url;
    assert_eq!(url, "https://api.deezer.com/search?q=linux+kernel&index=25");

    let results = parse(&engine, "deezer/search.json");
    // the tracks only
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].url, "https://www.deezer.com/track/3135556");
    assert_eq!(results[0].title, "Harder, Better, Faster, Stronger");
    assert_eq!(
        results[0].content,
        "Daft Punk - Discovery - Harder, Better, Faster, Stronger"
    );
    assert_eq!(
        results[0].iframe_src.as_deref(),
        Some("https://www.deezer.com/plugins/player?type=tracks&id=3135556")
    );
}

#[test]
fn fyyd() {
    let engine = engine("fyyd", "fyyd");
    let url = request(&engine, &context("en", None)).url;
    assert_eq!(
        url,
        "https://api.fyyd.de/0.2/search/podcast?term=linux+kernel&count=10&page=1"
    );

    let results = parse(&engine, "fyyd/search.json");
    assert_eq!(results.len(), 10);
    let first = &results[0];
    assert_eq!(first.url, "https://podcast.thelinuxexp.com/@tlenewspodcast");
    assert_eq!(first.title, "Linux & Open Source News");
    assert_eq!(first.published_date.as_deref(), Some("2026-10-09 02:26:10"));
    assert_eq!(metadata(first, "rank").as_deref(), Some("12"));
    assert_eq!(metadata(first, "episodes").as_deref(), Some("202"));
    // no category of its own
    assert_eq!(first.category, "other");
}

#[test]
fn podchaser() {
    let engine = engine("podchaser", "podchaser");
    let request = request(&engine, &context("en", None));
    assert_eq!(
        request.url,
        "https://api.podchaser.com/podcasts?filters%5Bterm%5D=linux+kernel&limit=25&offset=25\
         &sort_direction=desc&sort_order=SORT_ORDER_RELEVANCE"
    );
    assert_eq!(
        request.headers,
        [("Accept", "application/prs.podchaser.v2+json".to_string())]
    );

    let results = parse(&engine, "podchaser/search.json");
    assert_eq!(results.len(), 5);
    let second = &results[1];
    assert_eq!(second.url, "https://latenightlinux.com/feed/extra");
    assert_eq!(second.title, "Linux Dev Time");
    assert_eq!(metadata(second, "episodes").as_deref(), Some("164"));
    assert_eq!(
        metadata(second, "categories").as_deref(),
        Some("Technology, Software & IT")
    );
}

#[test]
fn yandex_music() {
    let engine = engine("yandex music", "yandex_music");
    let url = request(&engine, &context("ru", None)).url;
    assert_eq!(
        url,
        "https://music.yandex.ru/handlers/music-search.jsx?text=linux+kernel&page=1"
    );

    let results = parse(&engine, "yandex_music/search.json");
    assert_eq!(results.len(), 1);
    assert_eq!(
        results[0].url,
        "https://music.yandex.ru/album/678/track/12345"
    );
    assert_eq!(results[0].content, "[Open Source] Tux - Kernel");
    assert_eq!(
        results[0].iframe_src.as_deref(),
        Some("https://music.yandex.ru/iframe/track/12345/678")
    );
    let captcha = r#"<html><form action="/showcaptcha">"#;
    assert!(matches!(engine.parse(captcha), Err(EngineError::Captcha)));
}

#[test]
fn the_upstream_defaults_load_the_family() {
    let settings = sxn_core::settings::Settings::from_yaml("use_default_settings: true").unwrap();
    let registry = sxn_engines::EngineRegistry::from_settings(&settings);
    for name in [
        "bing videos",
        "google videos",
        "dailymotion",
        "vimeo",
        "sepiasearch",
        "bandcamp",
        "genius",
        "mixcloud",
        "soundcloud",
        "radio browser",
        "peertube",
        "odysee",
        "rumble",
        "bitchute",
        "media.ccc.de",
        "deezer",
        "fyyd",
        "podchaser",
        "bilibili",
        "niconico",
        "acfun",
        "iqiyi",
        "mediathekviewweb",
        "ina",
        "yandex music",
    ] {
        assert!(registry.get(name).is_some(), "{name} is not loaded");
    }
    assert!(registry.enabled_by_default("bing videos"));
    assert!(!registry.enabled_by_default("peertube"));
    assert_eq!(
        registry.get("radio browser").unwrap().categories(),
        ["music", "radio"]
    );
    assert!(registry.capabilities("google videos").time_range_support);
    assert_eq!(registry.capabilities("google videos").max_page, 50);
}
