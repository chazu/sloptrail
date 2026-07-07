//! End-to-end tests: index the multi-language fixtures under `tests/fixtures`,
//! then exercise the query engine over the resulting database. Symbol names are
//! unique across languages so single-symbol resolution is unambiguous.

use std::path::{Path, PathBuf};

use sloptrail_core::indexer::Indexer;
use sloptrail_core::model::{EdgeKind, SymbolKind};
use sloptrail_core::query::QueryEngine;

/// Copy the fixtures into a fresh temp directory and return (dir, db_path).
/// Each test gets its own isolated tree so the prune test can delete a file.
fn setup(name: &str) -> (PathBuf, String) {
    let base = std::env::temp_dir().join(format!("sloptrail-it-{}-{}", std::process::id(), name));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for entry in std::fs::read_dir(&fixtures).unwrap() {
        let e = entry.unwrap();
        if e.path().is_file() {
            std::fs::copy(e.path(), base.join(e.file_name())).unwrap();
        }
    }
    let db = base.join("index.db").to_string_lossy().to_string();
    (base, db)
}

fn index(dir: &Path, db: &str) {
    let indexer = Indexer::new(db).unwrap();
    indexer.index_directory(dir.to_str().unwrap()).unwrap();
}

#[test]
fn indexes_symbols_with_correct_kinds() {
    let (dir, db) = setup("kinds");
    index(&dir, &db);
    let engine = QueryEngine::open(&db).unwrap();

    // Rust Hound is a struct; Python Pup is a class.
    let hound = engine.find("Hound", None, 50).unwrap();
    assert!(
        hound.iter().any(|s| s.kind == SymbolKind::Struct && s.language == "rust"),
        "expected a Rust struct Hound, got: {:?}",
        hound.iter().map(|s| (&s.language, s.kind)).collect::<Vec<_>>()
    );
    let pup = engine.find("Pup", None, 50).unwrap();
    assert!(
        pup.iter().any(|s| s.kind == SymbolKind::Class && s.language == "python"),
        "expected a Python class Pup"
    );

    // Rust trait Barker.
    let barker = engine.find("Barker", Some("trait"), 50).unwrap();
    assert!(barker.iter().any(|s| s.name == "Barker" && s.language == "rust"));
}

#[test]
fn fts_search_handles_qualified_names() {
    // Regression: FTS5 reads `:` as a `column:term` filter, so `find Foo::bar` used
    // to error with "no such column: Foo". Searching a full qualified name must work.
    let (dir, db) = setup("fts_qualified");
    index(&dir, &db);
    let engine = QueryEngine::open(&db).unwrap();

    let qualified = engine
        .list(1000)
        .unwrap()
        .into_iter()
        .find(|s| s.qualified.contains("::"))
        .map(|s| s.qualified)
        .expect("fixtures should contain at least one `::`-qualified symbol");

    let hits = engine.find(&qualified, None, 50).unwrap();
    assert!(
        hits.iter().any(|s| s.qualified == qualified),
        "qualified FTS search for {:?} returned {:?}",
        qualified,
        hits.iter().map(|s| &s.qualified).collect::<Vec<_>>()
    );
}

#[test]
fn emits_implements_edges() {
    let (dir, db) = setup("implements");
    index(&dir, &db);
    let engine = QueryEngine::open(&db).unwrap();

    // Rust `impl Barker for Hound`.
    let rust_impls = engine.refs("Barker", Some(EdgeKind::Implements)).unwrap();
    assert!(
        rust_impls.iter().any(|(s, _)| s.name == "Hound"),
        "expected Hound to implement Barker, got: {:?}",
        rust_impls.iter().map(|(s, _)| &s.qualified).collect::<Vec<_>>()
    );

    // TS `class Pooch implements Critter`.
    let ts_impls = engine.refs("Critter", Some(EdgeKind::Implements)).unwrap();
    assert!(
        ts_impls.iter().any(|(s, _)| s.name == "Pooch"),
        "expected Pooch to implement Critter"
    );
}

#[test]
fn emits_inherits_edges() {
    let (dir, db) = setup("inherits");
    index(&dir, &db);
    let engine = QueryEngine::open(&db).unwrap();

    // Rust supertrait `trait NamedBarker: Barker`.
    let supers = engine.refs("Barker", Some(EdgeKind::Inherits)).unwrap();
    assert!(
        supers.iter().any(|(s, _)| s.name == "NamedBarker"),
        "expected NamedBarker to inherit Barker"
    );

    // Python `class Pup(Creature)`.
    let heirs = engine.refs("Creature", Some(EdgeKind::Inherits)).unwrap();
    assert!(
        heirs.iter().any(|(s, _)| s.name == "Pup" && s.language == "python"),
        "expected Python Pup to inherit Creature"
    );
}

#[test]
fn emits_type_ref_edges() {
    let (dir, db) = setup("typeref");
    index(&dir, &db);
    let engine = QueryEngine::open(&db).unwrap();

    // Rust `make_hound(collar: Collar) -> Hound` references type Collar.
    let collar_users = engine.refs("Collar", Some(EdgeKind::TypeRef)).unwrap();
    assert!(
        collar_users.iter().any(|(s, _)| s.name == "make_hound"),
        "expected make_hound to reference type Collar, got: {:?}",
        collar_users.iter().map(|(s, _)| &s.qualified).collect::<Vec<_>>()
    );
}

#[test]
fn indexes_zig_symbols_and_edges() {
    let (dir, db) = setup("zig");
    index(&dir, &db);
    let engine = QueryEngine::open(&db).unwrap();

    // Container type bound to a const, and a standalone fn.
    let widget = engine.find("Widget", None, 20).unwrap();
    assert!(
        widget.iter().any(|s| s.kind == SymbolKind::Struct && s.language == "zig"),
        "expected a Zig struct Widget, got: {:?}",
        widget.iter().map(|s| (&s.qualified, s.kind)).collect::<Vec<_>>()
    );
    let shade = engine.find("Shade", None, 20).unwrap();
    assert!(shade.iter().any(|s| s.kind == SymbolKind::Enum), "expected a Zig enum Shade");

    // Method qualified by its container.
    let area = engine.find("area", None, 20).unwrap();
    assert!(
        area.iter().any(|s| s.kind == SymbolKind::Method && s.qualified == "Widget::area"),
        "expected method Widget::area, got: {:?}",
        area.iter().map(|s| &s.qualified).collect::<Vec<_>>()
    );

    // Call edge: Widget::area and the test both call zig_double.
    let callers = engine.callers("zig_double").unwrap();
    assert!(
        callers.iter().any(|(s, _)| s.qualified.contains("area")),
        "expected zig_double called from area, got: {:?}",
        callers.iter().map(|(s, _)| &s.qualified).collect::<Vec<_>>()
    );

    // Type reference: make_widget returns / uses type Widget.
    let widget_refs = engine.refs("Widget", Some(EdgeKind::TypeRef)).unwrap();
    assert!(
        widget_refs.iter().any(|(s, _)| s.name == "make_widget"),
        "expected make_widget to reference type Widget, got: {:?}",
        widget_refs.iter().map(|(s, _)| &s.qualified).collect::<Vec<_>>()
    );
}

#[test]
fn emits_reference_edges_for_more_languages() {
    let (dir, db) = setup("morelangs");
    index(&dir, &db);
    let engine = QueryEngine::open(&db).unwrap();

    // Go: `func groom(f Fang) Fang` references type Fang.
    let go_types = engine.refs("Fang", Some(EdgeKind::TypeRef)).unwrap();
    assert!(
        go_types.iter().any(|(s, _)| s.name == "groom" && s.language == "go"),
        "expected groom to reference type Fang, got: {:?}",
        go_types.iter().map(|(s, _)| (&s.qualified, &s.language)).collect::<Vec<_>>()
    );

    // C: `Kibble portion(Kibble k)` references type Kibble.
    let c_types = engine.refs("Kibble", Some(EdgeKind::TypeRef)).unwrap();
    assert!(
        c_types.iter().any(|(s, _)| s.name == "portion" && s.language == "c"),
        "expected portion to reference type Kibble, got: {:?}",
        c_types.iter().map(|(s, _)| (&s.qualified, &s.language)).collect::<Vec<_>>()
    );

    // C++: `class Terrier : public Mastiff` inherits, and breed() references Mastiff.
    let cpp_inherits = engine.refs("Mastiff", Some(EdgeKind::Inherits)).unwrap();
    assert!(
        cpp_inherits.iter().any(|(s, _)| s.name == "Terrier"),
        "expected Terrier to inherit Mastiff, got: {:?}",
        cpp_inherits.iter().map(|(s, _)| &s.qualified).collect::<Vec<_>>()
    );
    let cpp_types = engine.refs("Mastiff", Some(EdgeKind::TypeRef)).unwrap();
    assert!(
        cpp_types.iter().any(|(s, _)| s.name == "breed"),
        "expected breed to reference type Mastiff, got: {:?}",
        cpp_types.iter().map(|(s, _)| &s.qualified).collect::<Vec<_>>()
    );

    // Ruby: `class Beagle < Wolf` inherits Wolf.
    let rb_inherits = engine.refs("Wolf", Some(EdgeKind::Inherits)).unwrap();
    assert!(
        rb_inherits.iter().any(|(s, _)| s.name == "Beagle"),
        "expected Beagle to inherit Wolf, got: {:?}",
        rb_inherits.iter().map(|(s, _)| &s.qualified).collect::<Vec<_>>()
    );

    // JavaScript: `class Retriever extends Spaniel` inherits Spaniel.
    let js_inherits = engine.refs("Spaniel", Some(EdgeKind::Inherits)).unwrap();
    assert!(
        js_inherits.iter().any(|(s, _)| s.name == "Retriever"),
        "expected Retriever to inherit Spaniel, got: {:?}",
        js_inherits.iter().map(|(s, _)| &s.qualified).collect::<Vec<_>>()
    );
}

#[test]
fn emits_contains_edges() {
    let (dir, db) = setup("contains");
    index(&dir, &db);
    let engine = QueryEngine::open(&db).unwrap();

    // Zig `Widget::area` is a method contained by the Widget container type.
    // refs() with Contains returns the *containing* symbol (incoming edge).
    let containers = engine.refs("area", Some(EdgeKind::Contains)).unwrap();
    assert!(
        containers.iter().any(|(s, _)| s.name == "Widget"),
        "expected Widget to contain area, got: {:?}",
        containers.iter().map(|(s, _)| (&s.qualified, s.kind)).collect::<Vec<_>>()
    );

    // Containment must not inflate the "most referenced" fan-in ranking:
    // a plain contained method should not be ranked purely for being contained.
    let stats = engine.stats(50).unwrap();
    let area_rank = stats.top_referenced.iter().find(|r| r.qualified == "Widget::area");
    assert!(
        area_rank.is_none(),
        "contained-only method Widget::area must not appear in fan-in ranking"
    );
}

#[test]
fn emits_import_edges() {
    let (dir, db) = setup("imports");
    index(&dir, &db);
    let engine = QueryEngine::open(&db).unwrap();

    // (imported symbol, importing file). refs() with Imports returns the import
    // statements (Import-kind symbols in the importing file) pointing at the def.
    let cases = [
        ("Sprocket", "rs_importer.rs"),
        ("Widgetizer", "py_importer.py"),
        ("Doohickey", "ts_importer.ts"),
        ("Gizmo", "js_importer.js"),
    ];
    for (name, importer_file) in cases {
        let imps = engine.refs(name, Some(EdgeKind::Imports)).unwrap();
        assert!(
            imps.iter().any(|(s, _)| s.file.ends_with(importer_file) && s.kind == SymbolKind::Import),
            "expected {name} to be imported by {importer_file}, got: {:?}",
            imps.iter().map(|(s, _)| (&s.file, s.kind)).collect::<Vec<_>>()
        );
    }

    // A query for an imported name must resolve to the real definition, not the
    // `import`/`use` line (resolve_symbol deprioritizes Import-kind symbols).
    let sprocket = engine.find("Sprocket", None, 50).unwrap();
    assert!(
        sprocket.iter().any(|s| s.kind == SymbolKind::Struct && s.file.ends_with("rs_provider.rs")),
        "the real Sprocket struct must still be findable"
    );
}

#[test]
fn extractor_version_bump_forces_full_reindex() {
    use sloptrail_core::db::Database;

    let (dir, db) = setup("extractor_version");
    index(&dir, &db); // first index stamps the current extractor version

    // A plain re-index with the same content skips everything (baseline).
    {
        let indexer = Indexer::new(&db).unwrap();
        let stats = indexer.index_directory(dir.to_str().unwrap()).unwrap();
        assert_eq!(stats.files_indexed, 0, "unchanged content should skip");
        assert!(stats.files_skipped > 0);
        assert!(!stats.extractor_upgraded);
    }

    // Simulate an older extractor by rolling back the stored stamp.
    {
        let d = Database::open(&db).unwrap();
        d.set_meta("extractor_version", "0").unwrap();
    }

    // Now a plain (non-full) re-index must re-extract everything and report the upgrade.
    let indexer = Indexer::new(&db).unwrap();
    let stats = indexer.index_directory(dir.to_str().unwrap()).unwrap();
    assert!(stats.files_indexed > 0, "version change must force re-extraction");
    assert_eq!(stats.files_skipped, 0, "nothing should be skipped after a version bump");
    assert!(stats.extractor_upgraded, "the extractor upgrade should be reported");

    // The stamp is refreshed, so the following run is quiet again.
    let indexer = Indexer::new(&db).unwrap();
    let stats = indexer.index_directory(dir.to_str().unwrap()).unwrap();
    assert!(!stats.extractor_upgraded);
    assert_eq!(stats.files_indexed, 0);
}

#[test]
fn resolves_callers() {
    let (dir, db) = setup("callers");
    index(&dir, &db);
    let engine = QueryEngine::open(&db).unwrap();

    // In sample.rs, Hound::speak calls rust_greet(); the name is globally unique.
    let callers = engine.callers("rust_greet").unwrap();
    assert!(
        callers.iter().any(|(s, _)| s.qualified.contains("speak")),
        "expected rust_greet to be called from speak, got: {:?}",
        callers.iter().map(|(s, _)| &s.qualified).collect::<Vec<_>>()
    );
}

#[test]
fn sloptrailignore_hides_from_browse_and_stats_but_not_drilldown() {
    let (dir, db) = setup("excludes");
    // A vendored file with a distinctive symbol, plus an ignore rule for it.
    std::fs::create_dir_all(dir.join("vendor")).unwrap();
    std::fs::write(
        dir.join("vendor/lib.rs"),
        "pub fn vendored_thing() -> u32 { 42 }\n",
    )
    .unwrap();
    std::fs::write(dir.join(".sloptrailignore"), "vendor/\n").unwrap();
    index(&dir, &db);

    let engine = QueryEngine::open(&db).unwrap();
    assert!(engine.excluded_count() >= 1, "vendor/lib.rs should be counted as excluded");

    // Browse list must not surface the vendored symbol...
    let browse = engine.list(500).unwrap();
    assert!(
        !browse.iter().any(|s| s.file.starts_with("vendor/")),
        "vendored files must be hidden from the browse list"
    );

    // ...nor should stats rank the vendored file.
    let stats = engine.stats(50).unwrap();
    assert!(
        !stats.top_files.iter().any(|c| c.label.starts_with("vendor/")),
        "vendored files must be hidden from insights"
    );

    // But it stays fully reachable: search still finds it, and it can be fetched by id.
    let found = engine.find("vendored_thing", None, 10).unwrap();
    let vendored = found
        .iter()
        .find(|s| s.name == "vendored_thing")
        .expect("search must still reach vendored code");
    assert!(engine.get(vendored.id).unwrap().is_some(), "drill-down by id must reach vendored code");
}

#[test]
fn prunes_deleted_files() {
    let (dir, db) = setup("prune");
    index(&dir, &db);

    {
        let engine = QueryEngine::open(&db).unwrap();
        assert!(!engine.tree("sample.py").unwrap().is_empty(), "python symbols should exist after first index");
    }

    // Delete the Python fixture and re-index.
    std::fs::remove_file(dir.join("sample.py")).unwrap();
    index(&dir, &db);

    let engine = QueryEngine::open(&db).unwrap();
    assert!(
        engine.tree("sample.py").unwrap().is_empty(),
        "symbols from the deleted file should be pruned"
    );
    // Other languages remain.
    assert!(!engine.tree("sample.rs").unwrap().is_empty(), "rust symbols should survive the prune");
}
