# Engine fixture coverage

Every engine implementation the factory builds (`registry::implementations()`:
the built-in kinds, the generic `json_engine` / `xpath` engines and the
upstream modules of the four families) has an offline test that builds the
request (URL, key parameters and headers) and parses a saved answer from
`tests/fixtures/` into results (title, url, content and the typed fields of
its template).  `tests/coverage.rs` fails when a module the factory can build
has no row here, or a row names a test or fixture that does not exist.

`typed_results.rs` reads the same fixtures of the papers, packages, places,
files and products and checks every field of their templates.

Source: "recorded live <date>" is a real answer from this network, trimmed to
what the parser reads (no cookies, tokens or personal data); "hand-built from
upstream's parser" is a minimal page written after `searx/engines/<module>.py`
because the site does not answer this network (the reason in brackets).

| Engine | Test | Fixture | Source |
|---|---|---|---|
| `json_engine` | `builtin_engines.rs::json_engine` | `mankier.json` | recorded live 2026-12-05 |
| `xpath` | `builtin_engines.rs::xpath` | `pubdev.html` | recorded live 2026-12-05 |
| `duckduckgo` | `builtin_engines.rs::duckduckgo` | `duckduckgo/search.html` | recorded live 2026-12-12 |
| `duckduckgo instant answer` | `builtin_engines.rs::duckduckgo_definitions` | `duckduckgo_definitions/paris.json`, `duckduckgo_definitions/github.json` | recorded live 2026-12-12; recorded live 2026-12-15 |
| `google` | `builtin_engines.rs::google` | `google/search.html` | hand-built from upstream's parser (google: JavaScript-only page) |
| `bing` | `builtin_engines.rs::bing` | `bing/search.html` | recorded live 2026-12-12 |
| `brave` | `builtin_engines.rs::brave` | `brave/web.html`, `brave/web_direct.html` | recorded live 2026-12-12; hand-built from upstream's parser (the variant of the page with direct links) |
| `brave images` | `builtin_engines.rs::brave_images` | `brave/images.html` | recorded live 2026-12-12 |
| `brave videos` | `builtin_engines.rs::brave_videos` | `brave/videos.html` | recorded live 2026-12-12 |
| `brave news` | `builtin_engines.rs::brave_news` | `brave/news.html` | recorded live 2026-12-12 |
| `startpage` | `builtin_engines.rs::startpage` | `startpage/search.html` | hand-built from upstream's parser (startpage: captcha) |
| `mojeek` | `builtin_engines.rs::mojeek` | `mojeek/search.html` | hand-built from upstream's parser (mojeek: captcha) |
| `wikipedia` | `builtin_engines.rs::wikipedia` | `wikipedia/search.json`, `wikipedia/summary.json` | recorded live 2026-12-12 |
| `wikidata` | `builtin_engines.rs::wikidata` | `wikidata/search.json`, `wikidata/labels.json`, `wikidata/entities.json` | recorded live 2026-12-12 |
| `wiby` | `builtin_engines.rs::wiby` | `wiby/search.json` | recorded live 2026-12-12 |
| `searxng instances` | `builtin_engines.rs::searxng_instances` | `searx_space/instances.json`, `searx_space/search.json` | recorded live 2026-12-12 (one broken instance added by hand) |
| `open food facts` | `builtin_engines.rs::open_food_facts` | `off_search.json`, `off_product.json` | recorded live 2026-12-05 |
| `archive.org` | `builtin_engines.rs::internet_archive` | `archive.json` | recorded live 2026-12-05 |
| `commons` | `builtin_engines.rs::wikicommons` | `commons.json` | recorded live 2026-12-05 |
| `openverse` | `builtin_engines.rs::openverse` | `openverse/search.json` | recorded live 2026-12-12 |
| `crates.io` | `builtin_engines.rs::package_registries` | `crates.json` | recorded live 2026-12-05 |
| `docker hub` | `builtin_engines.rs::package_registries` | `dockerhub.json` | recorded live 2026-12-05 |
| `pubmed` | `builtin_engines.rs::pubmed` | `pubmed/esearch.json`, `pubmed_esummary.json` | recorded live 2026-12-12; recorded live 2026-12-05 |
| `europepmc` | `builtin_engines.rs::europepmc` | `europepmc.json` | recorded live 2026-12-05 |
| `packagist` | `builtin_engines.rs::package_registries` | `packagist.json` | recorded live 2026-12-05 |
| `rubygems` | `builtin_engines.rs::package_registries` | `rubygems.json` | recorded live 2026-12-05 |
| `nuget` | `builtin_engines.rs::package_registries` | `nuget.json` | recorded live 2026-12-05 |
| `hex.pm` | `builtin_engines.rs::package_registries` | `hex.json` | recorded live 2026-12-05 |
| `maven` | `builtin_engines.rs::package_registries` | `maven.json` | recorded live 2026-12-05 |
| `maps` | `builtin_engines.rs::openstreetmap` | `nominatim.json` | recorded live 2026-12-05 |
| `books` | `builtin_engines.rs::openlibrary` | `openlibrary/search.json` | recorded live 2026-12-12 |
| `openalex` | `builtin_engines.rs::openalex` | `openalex.json` | recorded live 2026-12-05 |
| `musicbrainz` | `builtin_engines.rs::musicbrainz` | `musicbrainz/search.json` | recorded live 2026-12-12 |
| `mwmbl` | `builtin_engines.rs::mwmbl` | `mwmbl/search.json` | recorded live 2026-12-12 |
| `right_dao` | `builtin_engines.rs::right_dao` | `rightdao/search.html` | recorded live 2026-12-12 |
| `marginalia` | `builtin_engines.rs::marginalia` | `marginalia/search.html` | hand-built from upstream's parser (marginalia: 302 to the API (key)) |
| `seznam` | `builtin_engines.rs::seznam` | `seznam/search.html` | recorded live 2026-12-12 |
| `ecosia` | `builtin_engines.rs::ecosia` | `ecosia/search.html` | hand-built from upstream's parser (ecosia: bot check) |
| `yahoo` | `builtin_engines.rs::yahoo` | `yahoo/search.html` | hand-built from upstream's parser (yahoo: bot check redirect) |
| `presearch` | `builtin_engines.rs::presearch` | `presearch/search.html` | hand-built from upstream's parser (presearch: JavaScript app) |
| `qwant` | `builtin_engines.rs::qwant` | `qwant/web.json` | hand-built from upstream's parser (qwant: 403) |
| `demo_offline` | `builtin_engines.rs::demo_engines_answer_offline` | - | no HTTP (offline engine) |
| `demo_results` | `builtin_engines.rs::demo_engines_answer_offline` | - | no HTTP (offline engine) |
| `duckduckgo images` | `builtin_engines.rs::duckduckgo_images` | `duckduckgo_extra/vqd.html`, `duckduckgo_extra/images.json` | recorded live 2026-12-12 |
| `google images` | `builtin_engines.rs::google_images` | `google_images/search.html` | hand-built from upstream's parser (google: JavaScript-only page) |
| `bing images` | `builtin_engines.rs::bing_images` | `bing_images/search.html` | recorded live 2026-12-12 |
| `google news` | `builtin_engines.rs::google_news` | `google_news/search.rss` | recorded live 2026-12-12 |
| `duckduckgo news` | `builtin_engines.rs::duckduckgo_news` | `duckduckgo_extra/vqd.html`, `duckduckgo_extra/news.json` | recorded live 2026-12-12 |
| `bing news` | `builtin_engines.rs::bing_news` | `bing_news/search.html` | recorded live 2026-12-12 |
| `duckduckgo videos` | `builtin_engines.rs::duckduckgo_videos` | `duckduckgo_extra/vqd.html`, `duckduckgo_extra/videos.json` | recorded live 2026-12-12 |
| `youtube` | `builtin_engines.rs::youtube` | `youtube/search.html` | recorded live 2026-12-12 |
| `arxiv` | `builtin_engines.rs::arxiv` | `arxiv.xml` | recorded live 2026-12-05 |
| `crossref` | `builtin_engines.rs::crossref` | `crossref.json` | recorded live 2026-12-05 |
| `semantic scholar` | `builtin_engines.rs::semantic_scholar` | `semantic_scholar.json` | recorded live 2026-12-05 |
| `google scholar` | `builtin_engines.rs::google_scholar` | `google_scholar.html` | recorded live 2026-12-05 |
| `github` | `builtin_engines.rs::github` | `github.json` | recorded live 2026-12-05 |
| `stackoverflow` | `builtin_engines.rs::stackexchange` | `stackexchange/search.json` | recorded live 2026-12-12 |
| `reddit` | `builtin_engines.rs::reddit` | `reddit/search.json` | hand-built from upstream's parser (reddit: 403) |
| `hackernews` | `builtin_engines.rs::hackernews` | `hackernews/search.json` | recorded live 2026-12-12 |
| `currency_convert` | `builtin_engines.rs::currency` | `currency_ddg.js` | recorded live 2026-12-05 |
| `lingva` | `builtin_engines.rs::translators` | `lingva.json` | hand-built from upstream's parser (lingva: Cloudflare 403) |
| `dictzone` | `builtin_engines.rs::translators` | `dictzone.html` | hand-built from upstream's parser (dictzone: Cloudflare 403) |
| `translated` | `builtin_engines.rs::translators` | `mymemory.json` | recorded live 2026-12-05 |
| `libretranslate` | `builtin_engines.rs::translators` | `libretranslate.json` | hand-built from upstream's parser (libretranslate: API key) |
| `mozhi` | `builtin_engines.rs::translators` | `mozhi.json` | hand-built from upstream's parser (mozhi: server error) |
| `deepl` | `builtin_engines.rs::translators` | `deepl.json` | hand-built from upstream's parser (deepl: API key) |
| `wordnik` | `builtin_engines.rs::wordnik` | `wordnik.html` | recorded live 2026-12-05 |
| `bing_videos` | `av.rs::bing_videos` | `bing_videos/search.html` | recorded live 2026-12-06 |
| `google_videos` | `av.rs::google_videos` | `google_videos/search.html` | hand-built from upstream's parser (google: 403) |
| `dailymotion` | `av.rs::dailymotion` | `dailymotion/search.json` | recorded live 2026-12-06 |
| `vimeo` | `av.rs::vimeo` | `vimeo/search.json` | recorded live 2026-12-06 |
| `peertube` | `av.rs::sepiasearch_and_peertube` | `peertube/search.json` | recorded live 2026-12-06 |
| `sepiasearch` | `av.rs::sepiasearch_and_peertube` | `sepiasearch/search.json` | recorded live 2026-12-06 |
| `odysee` | `av.rs::odysee` | `odysee/search.json` | recorded live 2026-12-06 |
| `rumble` | `av.rs::rumble` | `rumble/search.html` | hand-built from upstream's parser (rumble: Cloudflare 403) |
| `bitchute` | `av.rs::bitchute` | `bitchute/search.json` | recorded live 2026-12-06 |
| `ccc_media` | `av.rs::ccc_media` | `ccc_media/search.json` | recorded live 2026-12-06 |
| `bilibili` | `av.rs::bilibili` | `bilibili/search.json` | recorded live 2026-12-06 |
| `niconico` | `av.rs::niconico` | `niconico/search.html` | recorded live 2026-12-06 |
| `acfun` | `av.rs::acfun` | `acfun/search.html` | recorded live 2026-12-06 |
| `iqiyi` | `av.rs::iqiyi` | `iqiyi/search.json` | recorded live 2026-12-06 |
| `mediathekviewweb` | `av.rs::mediathekviewweb` | `mediathekviewweb/search.json` | recorded live 2026-12-06 |
| `ina` | `av.rs::ina` | `ina/search.html` | recorded live 2026-12-06 |
| `bandcamp` | `av.rs::bandcamp` | `bandcamp/search.html` | hand-built from upstream's parser (bandcamp: JavaScript challenge) |
| `genius` | `av.rs::genius` | `genius/search.json` | recorded live 2026-12-06 |
| `mixcloud` | `av.rs::mixcloud` | `mixcloud/search.json` | recorded live 2026-12-06 |
| `soundcloud` | `av.rs::soundcloud` | `soundcloud/search.json` | recorded live 2026-12-06 |
| `radio_browser` | `av.rs::radio_browser` | `radio_browser/search.json` | recorded live 2026-12-06 |
| `deezer` | `av.rs::deezer` | `deezer/search.json` | hand-built from upstream's parser (deezer: no tracks for this network) |
| `fyyd` | `av.rs::fyyd` | `fyyd/search.json` | recorded live 2026-12-06 |
| `podchaser` | `av.rs::podchaser` | `podchaser/search.json` | recorded live 2026-12-06 |
| `yandex_music` | `av.rs::yandex_music` | `yandex_music/search.json` | hand-built from upstream's parser (yandex: captcha) |
| `500px` | `images.rs::px500` | `500px/search.json` | recorded live 2026-12-06 |
| `www1x` | `images.rs::www1x` | `www1x/search.xml` | recorded live 2026-12-06 |
| `pexels` | `images.rs::pexels` | `pexels/search.json` | recorded live 2026-12-06 |
| `picjumbo` | `images.rs::picjumbo` | `picjumbo/search.html` | hand-built from upstream's parser (picjumbo: blocked) |
| `pinterest` | `images.rs::pinterest` | `pinterest/search.json` | recorded live 2026-12-06 |
| `shopify_stock` | `images.rs::shopify_stock` | `shopify_stock/search.html` | recorded live 2026-12-06 |
| `stocksnap` | `images.rs::stocksnap` | `stocksnap/search.json` | recorded live 2026-12-06 |
| `unsplash` | `images.rs::unsplash` | `unsplash/search.json` | recorded live 2026-12-06 |
| `google_cse` | `images.rs::google_cse` | `google_cse/cse.js`, `google_cse/web.js`, `google_cse/image.js` | recorded live 2026-12-06 |
| `flickr_noapi` | `images.rs::flickr_noapi` | `flickr_noapi/search.html` | recorded live 2026-12-06 |
| `artic` | `images.rs::artic` | `artic/search.json` | hand-built from upstream's parser (artic: blocked) |
| `artstation` | `images.rs::artstation` | `artstation/search.json` | recorded live 2026-12-06 |
| `imgur` | `images.rs::imgur` | `imgur/search.html` | recorded live 2026-12-06 |
| `ipernity` | `images.rs::ipernity` | `ipernity/search.html` | recorded live 2026-12-06 |
| `giphy` | `images.rs::giphy` | `giphy/search.json` | hand-built from upstream's parser (giphy: hidden API key) |
| `pixabay` | `images.rs::pixabay` | `pixabay/images.json`, `pixabay/videos.json` | recorded live 2026-12-06 |
| `findthatmeme` | `images.rs::findthatmeme` | `findthatmeme/search.json` | recorded live 2026-12-06 |
| `frinkiac` | `images.rs::frinkiac` | `frinkiac/search.json` | recorded live 2026-12-06 |
| `flaticon` | `images.rs::flaticon` | `flaticon/search.json` | hand-built from upstream's parser (flaticon: blocked) |
| `iconify` | `images.rs::iconify` | `iconify/search.json` | recorded live 2026-12-06 |
| `lucide` | `images.rs::lucide` | `lucide/tags.json` | recorded live 2026-12-06 |
| `material_icons` | `images.rs::material_icons` | `material_icons/icons.json` | recorded live 2026-12-06 |
| `uxwing` | `images.rs::uxwing` | `uxwing/search.html` | recorded live 2026-12-06 |
| `selfhst` | `images.rs::selfhst` | `selfhst/index.json` | recorded live 2026-12-06 |
| `devicons` | `images.rs::devicons` | `devicons/devicon.json` | recorded live 2026-12-06 |
| `magnific` | `images.rs::magnific` | `magnific/search.json` | hand-built from upstream's parser (magnific: challenge) |
| `emojipedia` | `images.rs::emojipedia` | `emojipedia/search.html` | recorded live 2026-12-06 |
| `lemmy` | `social.rs::lemmy` | `lemmy/communities.json`, `lemmy/users.json`, `lemmy/posts.json`, `lemmy/comments.json` | recorded live 2026-12-06 |
| `mastodon` | `social.rs::mastodon` | `mastodon/accounts.json`, `mastodon/hashtags.json` | recorded live 2026-12-06 |
| `tootfinder` | `social.rs::tootfinder` | `tootfinder/search.json` | recorded live 2026-12-06 |
| `9gag` | `social.rs::ninegag` | `9gag/search.json` | recorded live 2026-12-06 |
| `discourse` | `social.rs::discourse` | `discourse/search.json` | recorded live 2026-12-06 |
| `boardreader` | `social.rs::boardreader` | `boardreader/home.html`, `boardreader/search.json` | recorded live 2026-12-06 |
| `reuters` | `social.rs::reuters` | `reuters/search.json` | hand-built from upstream's parser (reuters: DataDome captcha) |
| `tagesschau` | `social.rs::news_of_germany` | `tagesschau/search.json` | recorded live 2026-12-06 |
| `il_post` | `social.rs::news_of_italy` | `il_post/search.json` | recorded live 2026-12-06 |
| `ansa` | `social.rs::news_of_italy` | `ansa/search.html` | recorded live 2026-12-06 |
| `bpb` | `social.rs::news_of_germany` | `bpb/search.json` | recorded live 2026-12-06 |
| `destatis` | `social.rs::news_of_germany` | `destatis/search.html` | recorded live 2026-12-06 |
| `pypi` | `social.rs::pypi` | `pypi/search.html` | hand-built from upstream's parser (pypi.org: client challenge) |
| `steam` | `social.rs::app_stores` | `steam/search.json` | recorded live 2026-12-06 |
| `apple_app_store` | `social.rs::app_stores` | `apple_app_store/search.json` | recorded live 2026-12-06 |
| `google_play` | `social.rs::app_stores` | `google_play/apps.html`, `google_play/movies.html` | recorded live 2026-12-06 |
| `fdroid` | `social.rs::app_stores` | `fdroid/search.html` | recorded live 2026-12-06 |
| `apkmirror` | `social.rs::app_stores` | `apkmirror/search.html` | recorded live 2026-12-06 |
| `chefkoch` | `social.rs::chefkoch` | `chefkoch/search.json` | recorded live 2026-12-06 |
| `imdb` | `social.rs::movies` | `imdb/search.json` | recorded live 2026-12-06 |
| `rottentomatoes` | `social.rs::movies` | `rottentomatoes/search.html` | recorded live 2026-12-06 |
| `moviepilot` | `social.rs::movies` | `moviepilot/search.json` | recorded live 2026-12-06 |
| `senscritique` | `social.rs::movies` | `senscritique/search.json` | recorded live 2026-12-06 |
| `goodreads` | `social.rs::goodreads` | `goodreads/search.html` | recorded live 2026-12-06 |
| `photon` | `social.rs::photon` | `photon/search.json` | recorded live 2026-12-06 |
| `pdbe` | `social.rs::pdbe` | `pdbe/search.json` | recorded live 2026-12-06 |
| `archlinux` | `social.rs::archlinux` | `archlinux/search.html` | hand-built from upstream's parser (Arch Wiki: Anubis challenge) |
| `jisho` | `social.rs::dictionaries` | `jisho/search.json` | recorded live 2026-12-06 |
| `duden` | `social.rs::dictionaries` | `duden/search.html` | recorded live 2026-12-06 |
| `wttr` | `social.rs::wttr` | `wttr/berlin.json` | recorded live 2026-12-06 |
| `open_meteo` | `social.rs::open_meteo` | `open_meteo/geocoding.json`, `open_meteo/forecast.json` | recorded live 2026-12-06 |
| `duckduckgo_weather` | `social.rs::duckduckgo_weather` | `duckduckgo_weather/berlin.js` | recorded live 2026-12-06 |
| `mediawiki` | `misc.rs::mediawiki_gentoo` | `gentoo/search.json` | recorded live 2026-12-06 |
| `kickass` | `misc.rs::kickass` | `kickass/search.html` | hand-built from upstream's parser (kickass: connection timeout) |
| `piratebay` | `misc.rs::piratebay` | `piratebay/search.json` | recorded live 2026-12-06 |
| `solidtorrents` | `misc.rs::solidtorrents` | `solidtorrents/search.html` | hand-built from upstream's parser (solidtorrents: connection timeout) |
| `bt4g` | `misc.rs::bt4g` | `bt4g/search.rss` | hand-built from upstream's parser (bt4g: Cloudflare 403) |
| `1337x` | `misc.rs::x1337` | `1337x/search.html` | hand-built from upstream's parser (1337x: connection timeout) |
| `nyaa` | `misc.rs::nyaa` | `nyaa/search.html` | hand-built from upstream's parser (nyaa: connection timeout) |
| `tokyotoshokan` | `misc.rs::tokyotoshokan` | `tokyotoshokan/search.html` | hand-built from upstream's parser (tokyotosho: Cloudflare 403) |
| `btdigg` | `misc.rs::btdigg` | `btdigg/search.html` | recorded live 2026-12-06 |
| `gitea` | `misc.rs::gitea` | `gitea/search.json` | recorded live 2026-12-06 |
| `gitlab` | `misc.rs::gitlab` | `gitlab/search.json` | recorded live 2026-12-06 |
| `sourcehut` | `misc.rs::sourcehut` | `sourcehut/search.html` | hand-built from upstream's parser (sr.ht: bot check 418) |
| `npm` | `misc.rs::npm` | `npm/search.json` | recorded live 2026-12-06 |
| `pkg_go_dev` | `misc.rs::pkg_go_dev` | `pkg_go_dev/search.json` | recorded live 2026-12-06 |
| `lib_rs` | `misc.rs::lib_rs` | `lib_rs/search.html` | hand-built from upstream's parser (lib.rs: Cloudflare 403) |
| `metacpan` | `misc.rs::metacpan` | `metacpan/search.json` | recorded live 2026-12-06 |
| `alpinelinux` | `misc.rs::alpinelinux` | `alpinelinux/search.html` | recorded live 2026-12-06 |
| `voidlinux` | `misc.rs::voidlinux` | `voidlinux/search.json` | recorded live 2026-12-06 |
| `cachy_os` | `misc.rs::cachy_os` | `cachy_os/search.json` | recorded live 2026-12-06 |
| `huggingface` | `misc.rs::huggingface` | `huggingface/models.json`, `huggingface/datasets.json` | recorded live 2026-12-06 |
| `ollama` | `misc.rs::ollama` | `ollama/search.html` | recorded live 2026-12-06 |
| `microsoft_learn` | `misc.rs::microsoft_learn` | `microsoft_learn/search.json` | recorded live 2026-12-06 |
| `nvd` | `misc.rs::nvd` | `nvd/search.json` | recorded live 2026-12-06 |
| `annas_archive` | `misc.rs::annas_archive` | `annas_archive/search.html` | hand-built from upstream's parser (annas-archive: DDoS-Guard 403) |
| `findfiles` | `misc.rs::findfiles` | `findfiles/search.html` | hand-built from upstream's parser (findfiles: Cloudflare 403) |
