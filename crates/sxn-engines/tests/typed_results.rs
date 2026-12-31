//! The engines fill the template and the typed fields of their results
//! (paper, map, packages, files, products, images) from saved answers.

use sxn_core::model::{Package, Paper, Place, ResultKind, SearchResult};
use sxn_engines::extra::{
    Archive, Commons, Crates, DockerHub, EuropePmc, Products, PubMed, Registry, RegistryKind,
};
use sxn_engines::science::{Arxiv, Crossref, GoogleScholar, SemanticScholar};
use sxn_engines::tech::GitHub;
use sxn_engines::vertical::{Maps, Papers};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

fn paper(result: &SearchResult) -> &Paper {
    match &result.kind {
        ResultKind::Paper(paper) => paper,
        other => panic!("not a paper: {other:?}"),
    }
}

fn package(result: &SearchResult) -> &Package {
    match &result.kind {
        ResultKind::Package(package) => package,
        other => panic!("not a package: {other:?}"),
    }
}

#[test]
fn arxiv() {
    let results = Arxiv::parse(&fixture("arxiv.xml"));
    assert_eq!(results.len(), 2);
    let first = &results[0];
    // the abstract page, not the last link of the entry (the DOI)
    assert_eq!(first.url, "https://arxiv.org/abs/1404.5231v1");
    assert!(first.title.starts_with("Opening of a Gap in Graphene"));
    assert!(first.content.starts_with("We analyze"));
    assert_eq!(
        first.published_date.as_deref(),
        Some("2014-04-21T16:07:38Z")
    );
    assert_eq!(first.category, "science");
    let fields = paper(first);
    assert_eq!(fields.authors, ["E. Kogan", "M. Kaveh"]);
    assert_eq!(fields.doi, "10.4236/graphene.2014.32004");
    assert_eq!(fields.pdf_url, "https://arxiv.org/pdf/1404.5231v1");
    assert_eq!(fields.journal, r"Graphene, {\bf 3}, N 2, 20 (2014)");
    assert_eq!(
        fields.comments,
        "Latex, 4 pages. To be published in Graphene"
    );
    assert_eq!(fields.tags, ["cond-mat.mes-hall"]);
}

#[test]
fn arxiv_decodes_xml_references() {
    let xml = r#"<feed xmlns="http://www.w3.org/2005/Atom"><entry>
        <title> Research &amp; development &#x2603; </title>
        <summary>Science <![CDATA[<example>]]> &lt;test&gt;</summary>
        <author><name>A &amp; B</name></author>
        <link rel="alternate" href="https://example.com/?a=1&amp;b=2"/>
        <link title="pdf" href="https://example.com/&#112;aper"/>
        <category term="math&amp;science"/>
        <comment>before &custom; after</comment>
    </entry></feed>"#;
    let results = Arxiv::parse(xml);
    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(result.title, "Research & development ☃");
    assert_eq!(result.content, "Science <example> <test>");
    assert_eq!(result.url, "https://example.com/?a=1&b=2");
    let fields = paper(result);
    assert_eq!(fields.authors, ["A & B"]);
    assert_eq!(fields.pdf_url, "https://example.com/paper");
    assert_eq!(fields.tags, ["math&science"]);
    assert!(fields.comments.is_empty());
}

#[test]
fn crossref() {
    let results = Crossref::parse(&fixture("crossref.json")).unwrap();
    // the "component" (a figure) is left out
    assert_eq!(results.len(), 2);
    let chapter = &results[0];
    // a book chapter: the book with the chapter
    assert_eq!(
        chapter.title,
        "Graphene to Polymer/Graphene Nanocomposites (Graphene quantum dots, graphene nanoplatelets, and graphene nanoribbons with polymers)"
    );
    assert_eq!(
        chapter.url,
        "https://doi.org/10.1016/b978-0-323-90937-2.00013-7"
    );
    assert_eq!(chapter.published_date.as_deref(), Some("2022-01-01"));
    let fields = paper(chapter);
    assert_eq!(fields.authors, ["Ayesha Kausar"]);
    assert_eq!(fields.publisher, "Elsevier");
    assert_eq!(fields.pages, "91-116");
    assert_eq!(fields.kind, "book-chapter");
    assert_eq!(fields.isbn, ["9780323909372"]);
    assert_eq!(fields.doi, "10.1016/b978-0-323-90937-2.00013-7");
    assert_eq!(results[1].published_date.as_deref(), Some("2011-08-01"));
}

#[test]
fn semantic_scholar() {
    let results = SemanticScholar::parse(&fixture("semantic_scholar.json")).unwrap();
    assert_eq!(results.len(), 2);
    let fields = paper(&results[0]);
    assert_eq!(fields.authors, ["K. Novoselov", "A. Geim"]);
    assert_eq!(fields.journal, "Science");
    assert_eq!(fields.volume, "306");
    assert_eq!(fields.pages, "666-9");
    assert_eq!(fields.doi, "10.1126/science.1102896");
    assert_eq!(fields.pdf_url, "https://arxiv.org/pdf/cond-mat/0410550");
    assert_eq!(fields.comments, "54321 citations");
    assert_eq!(results[0].published_date.as_deref(), Some("2004-10-22"));
    // the nulls of the api are no error
    assert_eq!(results[1].content, "");
    assert_eq!(results[1].published_date.as_deref(), Some("2019"));
}

#[test]
fn google_scholar() {
    let results = GoogleScholar::parse(&fixture("google_scholar.html"));
    // the [CITATION] block has no link
    assert_eq!(results.len(), 1);
    let result = &results[0];
    assert_eq!(result.url, "https://www.nature.com/articles/nmat1849");
    assert_eq!(result.title, "The rise of graphene");
    assert_eq!(result.published_date.as_deref(), Some("2007"));
    let fields = paper(result);
    assert_eq!(fields.authors, ["AK Geim", "KS Novoselov"]);
    assert_eq!(fields.journal, "Nature materials");
    // the publisher is the host of the link: left out like upstream
    assert_eq!(fields.publisher, "");
    assert_eq!(fields.pdf_url, "https://arxiv.org/pdf/cond-mat/0702595");
    assert_eq!(fields.kind, "pdf");
    assert_eq!(fields.comments, "Cited by 51234");
}

#[test]
fn openalex() {
    let results = Papers::parse(&fixture("openalex.json")).unwrap();
    assert_eq!(results.len(), 2);
    let result = &results[0];
    assert_eq!(
        result.title,
        "Raman Spectrum of Graphene and Graphene Layers"
    );
    assert_eq!(result.published_date.as_deref(), Some("2006-10-30"));
    // the abstract is rebuilt from the inverted index
    assert!(!result.content.is_empty());
    let fields = paper(result);
    assert_eq!(fields.doi, "10.1103/physrevlett.97.187401");
    assert_eq!(fields.journal, "Physical Review Letters");
    assert_eq!(fields.publisher, "American Physical Society");
    assert_eq!(
        (fields.volume.as_str(), fields.number.as_str()),
        ("97", "18")
    );
    assert_eq!(fields.pages, "187401");
    assert_eq!(fields.pdf_url, "https://arxiv.org/pdf/cond-mat/0606284");
    assert_eq!(fields.issn.len(), 3);
    assert!(fields.comments.ends_with(" citations"));
    assert_eq!(paper(&results[1]).pages, "159-168");
}

#[test]
fn pubmed() {
    let results = PubMed::parse(&fixture("pubmed_esummary.json")).unwrap();
    assert_eq!(results.len(), 2);
    let result = &results[0];
    assert_eq!(result.url, "https://pubmed.ncbi.nlm.nih.gov/43138543/");
    assert_eq!(result.published_date.as_deref(), Some("2026-12-04"));
    let fields = paper(result);
    assert_eq!(fields.authors.len(), 8);
    assert_eq!(fields.authors[0], "Liu Y");
    assert_eq!(fields.journal, "ACS nano");
    assert_eq!(fields.doi, "10.1021/acsnano.6c15888");
    assert_eq!(fields.issn, ["1936-0851", "1936-086X"]);
    assert_eq!(fields.kind, "Journal Article");
}

#[test]
fn europe_pmc() {
    let results = EuropePmc::parse(&fixture("europepmc.json")).unwrap();
    assert_eq!(results.len(), 2);
    let first = paper(&results[0]);
    assert_eq!(first.authors[0], "Campos-Jara S");
    assert_eq!(first.authors.last().unwrap(), "Groot I");
    assert_eq!(first.issn, ["1932-7447", "1932-7455"]);
    assert_eq!(first.pages, "16632-16639");
    assert_eq!(
        first.pdf_url,
        "https://europepmc.org/articles/PMC13825876?pdf=render"
    );
    let second = &results[1];
    assert_eq!(second.url, "https://pubmed.ncbi.nlm.nih.gov/43005287/");
    assert_eq!(paper(second).doi, "10.31661/jbpe.v0i0.2508-1976");
    assert_eq!(second.published_date.as_deref(), Some("2026-12-01"));
}

#[test]
fn openstreetmap() {
    let results = Maps::parse(&fixture("nominatim.json"), "openstreetmap").unwrap();
    assert_eq!(results.len(), 2);
    let gate = &results[0];
    assert_eq!(gate.title, "Brandenburger Tor");
    assert_eq!(gate.url, "https://www.openstreetmap.org/way/518071791");
    let ResultKind::Map(Place {
        latitude,
        longitude,
        boundingbox,
        geojson,
        address,
        osm,
    }) = &gate.kind
    else {
        panic!("not a map result: {:?}", gate.kind);
    };
    assert_eq!(
        (latitude.as_str(), longitude.as_str()),
        ("52.5162699", "13.3777034")
    );
    assert_eq!(boundingbox.len(), 4);
    assert_eq!(geojson.as_ref().unwrap()["type"], "Polygon");
    let address = address.as_ref().unwrap();
    assert_eq!(address.road, "Pariser Platz");
    assert_eq!(address.house_number, "1");
    assert_eq!(address.locality, "Berlin");
    assert_eq!(address.postcode, "10117");
    assert_eq!(address.country, "Deutschland");
    let osm = osm.as_ref().unwrap();
    assert_eq!((osm.kind.as_str(), osm.id), ("way", 518071791));

    let ResultKind::Map(station) = &results[1].kind else {
        panic!("not a map result");
    };
    assert_eq!(station.geojson.as_ref().unwrap()["type"], "Point");
}

#[test]
fn github() {
    let results = GitHub::parse(&fixture("github.json")).unwrap();
    let serde = &results[0];
    assert_eq!(serde.title, "serde-rs/serde");
    assert_eq!(serde.content, "Rust / Serialization framework for Rust");
    assert_eq!(
        serde.published_date.as_deref(),
        Some("2026-12-04T20:11:02Z")
    );
    let fields = package(serde);
    assert_eq!(fields.package_name, "serde");
    assert_eq!(fields.maintainer, "serde-rs");
    assert_eq!(fields.popularity, "9876 stars");
    assert_eq!(fields.license_name, "Apache License 2.0");
    assert_eq!(
        fields.license_url,
        "https://spdx.org/licenses/Apache-2.0.html"
    );
    assert_eq!(fields.homepage, "https://serde.rs/");
    assert_eq!(
        fields.source_code_url,
        "https://github.com/serde-rs/serde.git"
    );
    assert_eq!(fields.tags.len(), 4);
    // "NOASSERTION" is no license url
    assert_eq!(package(&results[1]).license_url, "");
}

#[test]
fn package_registries() {
    let crates = Crates::parse(&fixture("crates.json")).unwrap();
    let serde = package(&crates[0]);
    assert_eq!(
        (serde.package_name.as_str(), serde.version.as_str()),
        ("serde", "1.0.229")
    );
    assert_eq!(serde.source_code_url, "https://github.com/serde-rs/serde");
    assert_eq!(serde.homepage, "https://serde.rs");
    assert_eq!(package(&crates[1]).homepage, "");

    let docker = DockerHub::parse(&fixture("dockerhub.json")).unwrap();
    // an official image lives under `_/`
    assert_eq!(docker[0].url, "https://hub.docker.com/_/nginx");
    assert_eq!(
        docker[1].url,
        "https://hub.docker.com/r/nginx/nginx-ingress"
    );
    assert_eq!(package(&docker[1]).maintainer, "nginx");
    assert!(package(&docker[0]).popularity.contains("pulls"));

    let packagist = Registry::parse(RegistryKind::Packagist, &fixture("packagist.json")).unwrap();
    let monolog = package(&packagist[0]);
    assert_eq!(monolog.package_name, "monolog/monolog");
    assert_eq!(monolog.maintainer, "monolog");
    assert_eq!(
        monolog.source_code_url,
        "https://github.com/Seldaek/monolog"
    );

    let gems = Registry::parse(RegistryKind::RubyGems, &fixture("rubygems.json")).unwrap();
    let rails = package(&gems[0]);
    assert_eq!(rails.version, "8.1.4.1");
    assert_eq!(rails.license_name, "MIT");
    assert_eq!(rails.maintainer, "David Heinemeier Hansson");
    assert_eq!(rails.homepage, "https://rubyonrails.org");

    let nuget = Registry::parse(RegistryKind::NuGet, &fixture("nuget.json")).unwrap();
    let json = package(&nuget[0]);
    assert_eq!(
        (json.package_name.as_str(), json.version.as_str()),
        ("Newtonsoft.Json", "13.0.4")
    );
    assert_eq!(json.maintainer, "James Newton-King");
    assert_eq!(json.homepage, "https://www.newtonsoft.com/json");

    let hex = Registry::parse(RegistryKind::Hex, &fixture("hex.json")).unwrap();
    let phoenix = package(&hex[0]);
    assert_eq!(phoenix.version, "1.8.17");
    assert_eq!(phoenix.license_name, "MIT");
    assert_eq!(
        phoenix.source_code_url,
        "https://github.com/phoenixframework/phoenix"
    );
    assert_eq!(phoenix.homepage, "https://phoenix.hexdocs.pm/");

    let maven = Registry::parse(RegistryKind::Maven, &fixture("maven.json")).unwrap();
    let guava = package(&maven[0]);
    assert_eq!(guava.package_name, "com.google.guava:guava");
    assert_eq!(guava.version, "33.4.8-jre");
    assert_eq!(
        maven[0].published_date.as_deref(),
        Some("2025-04-14T17:25:22")
    );

    for result in crates
        .iter()
        .chain(&docker)
        .chain(&gems)
        .chain(&hex)
        .chain(&maven)
    {
        assert_eq!(result.category, "it");
    }
}

#[test]
fn internet_archive() {
    let results = Archive::parse(&fixture("archive.json")).unwrap();
    assert_eq!(results.len(), 3);
    let ResultKind::File(file) = &results[0].kind else {
        panic!("an audio item is a file: {:?}", results[0].kind);
    };
    assert_eq!(file.mtype, "audio");
    assert_eq!(file.author, "StarTalk Radio");
    assert_eq!(file.size, "35.82 MB");
    assert_eq!(file.time, "2021-03-04T17:26:11Z");
    assert!(results[0].content.starts_with("Why did the US"));

    // a list of creators, a collection
    let mixed = r#"{"response":{"docs":[
        {"identifier":"a","title":"A","creator":["Ann","Bob"],"mediatype":"texts"},
        {"identifier":"b","title":"B","mediatype":"collection"}]}}"#;
    let results = Archive::parse(mixed).unwrap();
    let ResultKind::File(file) = &results[0].kind else {
        panic!("a text is a file");
    };
    assert_eq!(file.author, "Ann, Bob");
    assert_eq!(results[1].kind, ResultKind::Default);
}

#[test]
fn wikimedia_commons_images_have_a_preview() {
    let results = Commons::parse(&fixture("commons.json")).unwrap();
    assert_eq!(results.len(), 2);
    // the order of the search, not of the page ids
    assert_eq!(results[0].title, "Brandenburger Tor nachts.jpg");
    let image = &results[1];
    assert_eq!(
        image.url,
        "https://commons.wikimedia.org/wiki/File:Brandenburger_Tor_morgens.jpg"
    );
    // the tile shows the preview, the lightbox the original
    assert!(image
        .thumbnail
        .as_deref()
        .unwrap()
        .starts_with("https://thumb.wikimedia.org/wikipedia/commons/thumb/b/b1/Brandenburger_Tor_morgens.jpg/500px-"));
    assert!(image
        .img_src
        .as_deref()
        .unwrap()
        .starts_with("https://upload.wikimedia.org/wikipedia/commons/b/b1/"));
    assert_eq!(image.content, "The Brandenburg Gate in Berlin , Germany");
    let ResultKind::Image(fields) = &image.kind else {
        panic!("not an image");
    };
    assert_eq!(fields.resolution, "5009 x 3347");
    assert_eq!(fields.img_format, "image/jpeg");
    assert_eq!(fields.filesize, "9.74 MB");
    assert_eq!(
        image.metadata.as_deref().unwrap(),
        [
            ("width".to_string(), "5009".to_string()),
            ("height".to_string(), "3347".to_string())
        ]
    );
}

#[test]
fn open_food_facts_products() {
    let detail = fixture("off_product.json");
    let stores = r#"{"code":"00000024","product":{"brands":"Ferrero","stores":"Carrefour, Lidl"}}"#;
    let results =
        Products::parse(&fixture("off_search.json"), &[detail, stores.to_string()]).unwrap();
    assert_eq!(results.len(), 2);
    let ResultKind::Product(product) = &results[0].kind else {
        panic!("not a product");
    };
    assert_eq!(product.merchant, "Carrefour, Lidl");
    assert_eq!(results[0].content, "Ferrero");
    let ResultKind::Product(product) = &results[1].kind else {
        panic!("not a product");
    };
    assert_eq!(product.merchant, "");
    assert_eq!(results[1].category, "shopping");
}
