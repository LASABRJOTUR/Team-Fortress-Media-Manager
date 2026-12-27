//! Whole-flow tests on a pretend TF2 folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tempfile::TempDir;
use tfmm::config::Config;
use tfmm::library::{Library, OnConflict};
use tfmm::worker::{self, Command};

fn write(path: PathBuf, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn make_hud(dir: &Path, name: &str) {
    write(dir.join("info.vdf"), &format!("\"{name}\"\n{{\n\t\"ui_version\"\t\"3\"\n}}"));
    write(dir.join("resource/clientscheme.res"), "Scheme{}");
    write(dir.join("scripts/hudlayout.res"), name);
    write(dir.join("cfg/menu.cfg"), &format!("echo #base ../../custom/{name}/resource/x.res"));
}

fn game() -> (TempDir, PathBuf, Library) {
    let t = tempfile::tempdir().unwrap();
    let tf2 = t.path().join("Team Fortress 2");
    write(tf2.join("tf/gameinfo.txt"), "");
    let custom = tf2.join("tf/custom");
    // The kinds of things people really have in there.
    write(custom.join("vote_eraser/info.vdf"), "\"x\"{\"ui_version\" \"3\"}");
    write(custom.join("vote_eraser/resource/ui/votehud.res"), "");
    write(custom.join("replayxhair/info.vdf"), "\"x\"{\"ui_version\" \"3\"}");
    write(custom.join("replayxhair/scripts/tf_weapon_bat.txt"), "");
    write(custom.join("hitsound/sound/ui/hitsound.wav"), "");
    write(custom.join("workshop/x.txt"), "");
    write(custom.join("mod.vpk"), "");
    let library = Library::new(&tf2);
    library.prepare().unwrap();
    (t, tf2, library)
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    v.sort();
    v
}

#[test]
fn only_real_huds_are_listed_and_moved() {
    let (t, _, lib) = game();
    let mut config = Config::default();
    make_hud(&lib.custom.join("danihud"), "danihud");
    let before = names(&lib.custom);
    assert_eq!(lib.scan(&config).iter().map(|h| h.folder.as_str()).collect::<Vec<_>>(), ["danihud"]);

    let download = t.path().join("flawhud-master");
    make_hud(&download, "flawhud");
    let staged = lib.stage(&download).unwrap();
    assert_eq!(staged.len(), 1);
    assert_eq!(lib.add(&staged[0], OnConflict::KeepBoth).unwrap(), "flawhud");
    drop(staged);
    assert!(download.join("info.vdf").exists(), "the download is left alone");

    let path = |name: &str, c: &Config| lib.scan(c).into_iter().find(|h| h.folder == name).unwrap().path;
    lib.switch(Some(&path("flawhud", &config)), &mut config).unwrap();
    assert!(lib.custom.join("flawhud/scripts/hudlayout.res").exists());
    assert!(!lib.custom.join("danihud").exists());
    // Edits made while a HUD is on must survive switching away and back.
    write(lib.custom.join("flawhud/my_edit.txt"), "mine");
    lib.switch(None, &mut config).unwrap();
    assert!(lib.scan(&config).iter().all(|h| !h.active));
    lib.switch(Some(&path("flawhud", &config)), &mut config).unwrap();
    assert_eq!(fs::read_to_string(lib.custom.join("flawhud/my_edit.txt")).unwrap(), "mine");
    lib.switch(Some(&path("danihud", &config)), &mut config).unwrap();
    assert_eq!(names(&lib.custom), before, "every other mod is still there");
    assert_eq!(names(&lib.store), ["flawhud"], "no temporary files left behind");
}

#[test]
fn a_failed_switch_changes_nothing() {
    let (_t, _, lib) = game();
    let mut config = Config::default();
    make_hud(&lib.custom.join("one"), "one");
    make_hud(&lib.store.join("hitsound"), "hitsound"); // same name as a sound mod
    let (custom, store) = (names(&lib.custom), names(&lib.store));
    let error = lib.switch(Some(&lib.store.join("hitsound")), &mut config).unwrap_err();
    assert!(error.contains("hitsound"), "{error}");
    assert_eq!((names(&lib.custom), names(&lib.store)), (custom, store));
}

#[test]
fn replacing_the_active_hud_keeps_it_active() {
    let (t, _, lib) = game();
    make_hud(&lib.custom.join("budhud"), "budhud");
    let update = t.path().join("budhud-master");
    make_hud(&update, "budhud");
    write(update.join("new.txt"), "v2");
    let staged = lib.stage(&update).unwrap();
    assert!(lib.conflicts(&staged[0]));
    assert_eq!(lib.add(&staged[0], OnConflict::KeepBoth).unwrap(), "budhud-2");
    let staged = lib.stage(&update).unwrap();
    lib.add(&staged[0], OnConflict::Replace).unwrap();
    assert!(lib.custom.join("budhud/new.txt").exists());
}

#[test]
fn refuses_what_is_already_there_and_what_is_not_a_hud() {
    let (t, tf2, lib) = game();
    make_hud(&lib.custom.join("one"), "one");
    for p in [lib.custom.join("one"), lib.custom.clone(), tf2.clone()] {
        assert!(lib.stage(&p).unwrap_err().contains("already"));
    }
    write(t.path().join("photos/a.png"), "");
    assert!(lib.stage(&t.path().join("photos")).unwrap_err().contains("No HUD"));
}

#[test]
fn switching_waits_for_tf2_to_close() {
    let (_t, tf2, lib) = game();
    make_hud(&lib.store.join("one"), "one");
    let playing = Arc::new(AtomicBool::new(true));
    let check = playing.clone();
    let config = Config { tf2_dir: Some(tf2), ..Default::default() };
    // Keep the test's settings away from the real ones.
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("XDG_CONFIG_HOME", home.path()) };
    let (tx, state) = worker::start_with(config, Box::new(move |_| check.load(Ordering::SeqCst)), || {});
    let wait = |what: &str, ok: &dyn Fn(&worker::State) -> bool| {
        let start = Instant::now();
        while !ok(&state.lock().unwrap()) {
            assert!(start.elapsed() < Duration::from_secs(8), "timed out: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait("list", &|s| s.huds.len() == 1);
    tx.send(Command::Switch(Some(lib.store.join("one")))).unwrap();
    wait("queue", &|s| s.pending.is_some());
    assert!(lib.store.join("one").exists());
    playing.store(false, Ordering::SeqCst);
    wait("switch", &|s| s.pending.is_none() && s.huds[0].active);
    assert!(lib.custom.join("one").exists());
}

#[test]
fn pictures_are_let_go_after_saving() {
    use tfmm::{decal, picture::Fit};
    let (t, tf2, _) = game();
    let source = t.path().join("me.png");
    image::RgbaImage::from_pixel(300, 200, image::Rgba([200, 20, 20, 255])).save(&source).unwrap();
    let home = tempfile::tempdir().unwrap();
    unsafe { std::env::set_var("XDG_CONFIG_HOME", home.path()) };
    let config = Config { tf2_dir: Some(tf2), ..Default::default() };
    let (tx, state) = worker::start_with(config, Box::new(|_| false), || {});
    let until = |ok: &dyn Fn(&worker::State) -> bool| {
        let start = Instant::now();
        while !ok(&state.lock().unwrap()) {
            assert!(start.elapsed() < Duration::from_secs(8));
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    tx.send(Command::LoadPictures(vec![source])).unwrap();
    until(&|s| s.pictures.is_some());
    let picture = decal::prepare(&state.lock().unwrap().pictures.as_ref().unwrap().0, decal::Item::PhotoBadge, Fit::Crop, [0; 4]);
    let to = t.path().join("out.png");
    tx.send(Command::SavePicture { to: to.clone(), picture: Box::new(picture), item: decal::Item::PhotoBadge }).unwrap();
    until(&|s| s.pictures.is_none() && s.message.is_some());
    assert_eq!(image::open(to).unwrap().into_rgba8().dimensions(), (256, 256));
}

/// Set TFMM_HUDS to a folder of real downloads to check them too.
#[test]
fn real_downloads() {
    let Some(dir) = std::env::var_os("TFMM_HUDS") else { return };
    let (_t, _, lib) = game();
    for file in fs::read_dir(dir).unwrap().flatten() {
        let start = Instant::now();
        let staged = lib.stage(&file.path());
        let took = start.elapsed();
        match staged {
            Err(e) => println!("{:?}: {e}", file.file_name()),
            Ok(s) => {
                for hud in &s {
                    println!("{:?} -> {:?} in {took:.1?}", file.file_name(), lib.add(hud, OnConflict::KeepBoth));
                }
            }
        }
    }
    for h in lib.scan(&Config::default()) {
        assert_eq!(h.problem, None, "{}", h.folder);
    }
}
