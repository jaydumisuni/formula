mod fixture;
use formula_store::{BlobStore, GenerationIndex};
use std::{fs, io};

#[test]
fn fresh_roots_replay_identical_generation_digests() {
    let base = fixture::private_temp_dir().join(format!(
        "formula-fresh-root-digest-replay-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    let mut observations = Vec::new();
    for run in 0..2 {
        let root = base.join(format!("run-{run}"));
        let store = BlobStore::new(root.join("store"));
        let index = GenerationIndex::new(root.join("index"));
        let first = store.put(b"canonical generation one").unwrap();
        let second = store.put(b"canonical generation two").unwrap();
        index.publish(&store, 1, first).unwrap();
        index.publish(&store, 2, second).unwrap();
        assert_eq!(
            index.verified_active_generation(&store).unwrap(),
            (2, second)
        );
        assert_eq!(index.historical_manifest(1).unwrap(), first);
        assert_eq!(index.historical_manifest(2).unwrap(), second);
        observations.push((
            first,
            second,
            fs::read(root.join("index/active-generation")).unwrap(),
            fs::read(root.join("index/generations/1.manifest")).unwrap(),
            fs::read(root.join("index/generations/2.manifest")).unwrap(),
        ));
    }
    assert_eq!(observations[0], observations[1]);
    fs::remove_dir_all(base).unwrap();
}

// The child terminates without unwinding after staging a history temp. This
// exercises an actual process boundary, not merely an in-process fixture.
#[test]
fn interrupted_history_child_helper() {
    let Ok(root) = std::env::var("FORMULA_INTERRUPTED_HISTORY_CHILD_ROOT") else {
        return;
    };
    let pending =
        std::path::Path::new(&root).join("index/generations/2.manifest.tmp-interrupted-child");
    fs::write(pending, b"partial history from terminated process").unwrap();
    std::process::abort();
}

#[test]
fn terminated_history_writer_cannot_block_next_generation() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-terminated-history-writer-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let second = store.put(b"second").unwrap();
    index.publish(&store, 1, first).unwrap();

    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("interrupted_history_child_helper")
        .arg("--nocapture")
        .env("FORMULA_INTERRUPTED_HISTORY_CHILD_ROOT", &root)
        .status()
        .unwrap();
    assert!(!status.success(), "child must terminate abnormally");
    let pending = root.join("index/generations/2.manifest.tmp-interrupted-child");
    assert_eq!(
        fs::read(&pending).unwrap(),
        b"partial history from terminated process"
    );
    assert_eq!(index.active_generation().unwrap(), (1, first));
    index.publish(&store, 2, second).unwrap();
    assert_eq!(
        index.verified_active_generation(&store).unwrap(),
        (2, second)
    );
    assert_eq!(index.historical_manifest(1).unwrap(), first);
    assert_eq!(index.historical_manifest(2).unwrap(), second);
    assert_eq!(
        fs::read(&pending).unwrap(),
        b"partial history from terminated process"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_pointer_temp_does_not_block_atomic_publication() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-atomicity-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let old = store.put(b"old").unwrap();
    let next = store.put(b"next").unwrap();
    index.publish(&store, 1, old).unwrap();

    let pending = root
        .join("index")
        .join(format!("active-generation.tmp-{}-0", std::process::id()));
    fs::write(&pending, b"simulated interrupted write").unwrap();
    assert_eq!(index.active_generation().unwrap(), (1, old));

    // The stale temp remains untouched while a fresh slot publishes atomically.
    index.publish(&store, 2, next).unwrap();
    assert_eq!(fs::read(&pending).unwrap(), b"simulated interrupted write");
    assert_eq!(index.historical_manifest(2).unwrap(), next);
    assert_eq!(index.active_generation().unwrap(), (2, next));
    assert_eq!(index.historical_manifest(1).unwrap(), old);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn interrupted_history_temp_preserved_during_next_publication() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-interrupted-history-temp-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let second = store.put(b"second").unwrap();
    index.publish(&store, 1, first).unwrap();

    // Simulate a crash after opening a history temp but before installation.
    let interrupted = root
        .join("index/generations")
        .join(format!("2.manifest.tmp-{}-0", std::process::id()));
    fs::write(&interrupted, b"partial history digest").unwrap();
    index.publish(&store, 2, second).unwrap();

    assert_eq!(fs::read(&interrupted).unwrap(), b"partial history digest");
    assert_eq!(index.historical_manifest(1).unwrap(), first);
    assert_eq!(index.historical_manifest(2).unwrap(), second);
    assert_eq!(
        index.verified_active_generation(&store).unwrap(),
        (2, second)
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn durable_history_ahead_of_pointer_recovers_only_matching_generation() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-interrupted-pointer-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let second = store.put(b"second").unwrap();
    index.publish(&store, 1, first).unwrap();

    // Reproduce the durable history / active-pointer crash window without
    // claiming a real process-kill or power-loss durability qualification.
    let history = root.join("index/generations/2.manifest");
    fs::write(&history, second.to_hex()).unwrap();
    assert_eq!(
        index.publish(&store, 1, first).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 2, first).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );

    // Exact-history retry completes the interrupted publication.
    index.publish(&store, 2, second).unwrap();
    assert_eq!(
        index.verified_active_generation(&store).unwrap(),
        (2, second)
    );
    assert_eq!(index.historical_manifest(1).unwrap(), first);
    assert_eq!(index.historical_manifest(2).unwrap(), second);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn interrupted_pointer_retry_requires_durable_manifest_blob() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-interrupted-pointer-missing-blob-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let other = BlobStore::new(root.join("other"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let absent = other.put(b"missing-at-recovery").unwrap();
    index.publish(&store, 1, first).unwrap();
    let pointer_before = fs::read(root.join("index/active-generation")).unwrap();

    // History is durable but its referenced blob is unavailable in the
    // authorized store. A matching retry must not advance the pointer.
    let history = root.join("index/generations/2.manifest");
    fs::write(&history, absent.to_hex()).unwrap();
    assert_eq!(
        index.publish(&store, 2, absent).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(index.historical_manifest(2).unwrap(), absent);
    // A rejected retry must not mutate the previously durable pointer.
    assert_eq!(
        fs::read(root.join("index/active-generation")).unwrap(),
        pointer_before
    );
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );

    // Once the exact blob arrives, the original history can be resumed.
    assert_eq!(store.put(b"missing-at-recovery").unwrap(), absent);
    assert_eq!(
        fs::read(root.join("index/active-generation")).unwrap(),
        pointer_before
    );
    index.publish(&store, 2, absent).unwrap();
    assert_eq!(
        index.verified_active_generation(&store).unwrap(),
        (2, absent)
    );
    assert_eq!(index.historical_manifest(1).unwrap(), first);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn corrupt_historical_manifest_cannot_activate_new_generation() {
    let root =
        fixture::private_temp_dir().join(format!("formula-corrupt-history-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let second = store.put(b"second").unwrap();
    index.publish(&store, 1, first).unwrap();

    let history = root.join("index/generations/2.manifest");
    fs::write(&history, format!("{}\n", second.to_hex())).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&history, fs::Permissions::from_mode(0o600)).unwrap();
    }
    assert_eq!(
        index.publish(&store, 2, second).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );

    fs::remove_dir_all(root).unwrap();
}

#[test]
fn older_generation_cannot_replace_active_generation() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-rollback-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let older = store.put(b"older").unwrap();
    let current = store.put(b"current").unwrap();
    let newer = store.put(b"newer").unwrap();

    index.publish(&store, 5, current).unwrap();
    assert_eq!(
        index.publish(&store, 4, older).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    assert!(!root.join("index/generations/4.manifest").exists());
    assert_eq!(index.active_generation().unwrap(), (5, current));

    index.publish(&store, 6, newer).unwrap();
    assert_eq!(index.active_generation().unwrap(), (6, newer));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn corrupt_active_pointer_blocks_new_publication() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-corrupt-active-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let current = store.put(b"current").unwrap();
    let newer = store.put(b"newer").unwrap();

    index.publish(&store, 5, current).unwrap();
    fs::write(root.join("index/active-generation"), b"corrupt").unwrap();
    assert_eq!(
        index.publish(&store, 6, newer).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!root.join("index/generations/6.manifest").exists());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinked_active_pointer_cannot_publish_or_replay() {
    use std::os::unix::fs::symlink;

    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-symlink-active-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let current = store.put(b"current").unwrap();
    let next = store.put(b"next").unwrap();
    index.publish(&store, 5, current).unwrap();

    let pointer = root.join("index/active-generation");
    let external = root.join("external-pointer");
    fs::write(&external, format!("5\n{}", current.to_hex())).unwrap();
    fs::remove_file(&pointer).unwrap();
    symlink(&external, &pointer).unwrap();

    assert_eq!(
        index.publish(&store, 6, next).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!root.join("index/generations/6.manifest").exists());
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinked_history_entry_rejected_for_replay_and_publication() {
    use std::os::unix::fs::symlink;

    let root =
        fixture::private_temp_dir().join(format!("formula-history-symlink-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let digest = store.put(b"manifest").unwrap();
    index.publish(&store, 1, digest).unwrap();

    let history = root.join("index/generations/1.manifest");
    let external = root.join("external-history");
    fs::write(&external, digest.to_hex()).unwrap();
    fs::remove_file(&history).unwrap();
    symlink(&external, &history).unwrap();

    assert_eq!(
        index.historical_manifest(1).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 1, digest).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(fs::read_to_string(external).unwrap(), digest.to_hex());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn nonregular_history_entry_rejected() {
    let root =
        fixture::private_temp_dir().join(format!("formula-history-dir-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let digest = store.put(b"manifest").unwrap();
    index.publish(&store, 1, digest).unwrap();
    let history = root.join("index/generations/1.manifest");
    fs::remove_file(&history).unwrap();
    fs::create_dir(&history).unwrap();
    assert_eq!(
        index.historical_manifest(1).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 1, digest).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinked_generation_index_root_cannot_publish_or_replay() {
    use std::os::unix::fs::symlink;

    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-symlink-root-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("outside/generations")).unwrap();
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let current = store.put(b"current").unwrap();
    let next = store.put(b"next").unwrap();
    fs::write(
        root.join("outside/generations/1.manifest"),
        current.to_hex(),
    )
    .unwrap();
    fs::write(
        root.join("outside/active-generation"),
        format!("1\n{}", current.to_hex()),
    )
    .unwrap();
    symlink(root.join("outside"), root.join("index")).unwrap();

    assert_eq!(
        index.historical_manifest(1).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 2, next).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!root.join("outside/generations/2.manifest").exists());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn symlinked_history_directory_cannot_publish_or_replay() {
    use std::os::unix::fs::symlink;

    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-symlink-directory-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let second = store.put(b"second").unwrap();
    index.publish(&store, 1, first).unwrap();

    let history_dir = root.join("index/generations");
    let external_dir = root.join("external-history");
    fs::rename(&history_dir, &external_dir).unwrap();
    symlink(&external_dir, &history_dir).unwrap();

    assert_eq!(
        index.historical_manifest(1).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 2, second).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!external_dir.join("2.manifest").exists());
    assert_eq!(
        fs::read_to_string(external_dir.join("1.manifest")).unwrap(),
        first.to_hex()
    );
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn hardlinked_history_entry_cannot_publish_or_replay() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-hardlink-history-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let second = store.put(b"second").unwrap();
    index.publish(&store, 1, first).unwrap();

    let history = root.join("index/generations/1.manifest");
    let external = root.join("external-history.manifest");
    fs::hard_link(&history, &external).unwrap();

    assert_eq!(
        index.historical_manifest(1).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 2, second).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!root.join("index/generations/2.manifest").exists());
    assert_eq!(fs::read_to_string(external).unwrap(), first.to_hex());
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn hardlinked_active_pointer_cannot_publish_or_replay() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-hardlink-active-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let second = store.put(b"second").unwrap();
    index.publish(&store, 1, first).unwrap();

    let pointer = root.join("index/active-generation");
    let external = root.join("external-active");
    fs::hard_link(&pointer, &external).unwrap();

    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 2, second).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!root.join("index/generations/2.manifest").exists());
    assert_eq!(
        fs::read_to_string(external).unwrap(),
        format!("1\n{}", first.to_hex())
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_history_temp_does_not_publish_partial_digest() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-history-temp-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let second = store.put(b"second").unwrap();
    index.publish(&store, 1, first).unwrap();

    let pending = root
        .join("index/generations")
        .join(format!("2.manifest.tmp-{}-0", std::process::id()));
    fs::write(&pending, b"interrupted partial history").unwrap();
    assert!(!root.join("index/generations/2.manifest").exists());

    index.publish(&store, 2, second).unwrap();
    assert_eq!(fs::read(&pending).unwrap(), b"interrupted partial history");
    assert_eq!(index.historical_manifest(2).unwrap(), second);
    assert_eq!(index.active_generation().unwrap(), (2, second));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn corrupt_future_history_cannot_mask_stale_active_generation() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-future-corrupt-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    index.publish(&store, 1, first).unwrap();

    // Atomic history publication cannot produce this leaf. Treat an injected
    // malformed higher generation as an integrity failure, not permission to
    // replay an older active pointer.
    fs::write(root.join("index/generations/2.manifest"), b"corrupt").unwrap();
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 1, first).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_identical_history_publication_preserves_one_binding() {
    use std::sync::{Arc, Barrier};
    use std::thread;

    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-history-concurrent-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = Arc::new(BlobStore::new(root.join("store")));
    let index = Arc::new(GenerationIndex::new(root.join("index")));
    let digest = store.put(b"concurrent manifest").unwrap();
    let barrier = Arc::new(Barrier::new(2));

    let workers: Vec<_> = (0..2)
        .map(|_| {
            let store = Arc::clone(&store);
            let index = Arc::clone(&index);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                index.publish(&store, 1, digest)
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap().unwrap();
    }

    assert_eq!(index.historical_manifest(1).unwrap(), digest);
    assert_eq!(index.active_generation().unwrap(), (1, digest));
    assert_eq!(
        fs::read_to_string(root.join("index/generations/1.manifest")).unwrap(),
        digest.to_hex()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_conflicting_history_publication_cannot_rebind_generation() {
    use std::sync::{Arc, Barrier};
    use std::thread;

    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-history-conflict-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = Arc::new(BlobStore::new(root.join("store")));
    let index = Arc::new(GenerationIndex::new(root.join("index")));
    let first = store.put(b"first candidate").unwrap();
    let second = store.put(b"second candidate").unwrap();
    let barrier = Arc::new(Barrier::new(2));

    let workers: Vec<_> = [first, second]
        .into_iter()
        .map(|digest| {
            let store = Arc::clone(&store);
            let index = Arc::clone(&index);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                index.publish(&store, 1, digest)
            })
        })
        .collect();
    let results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();

    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| result
                .as_ref()
                .is_err_and(|error| error.kind() == io::ErrorKind::AlreadyExists))
            .count(),
        1
    );
    let bound = index.historical_manifest(1).unwrap();
    assert!(bound == first || bound == second);
    assert_eq!(index.active_generation().unwrap(), (1, bound));
    assert_eq!(
        fs::read_to_string(root.join("index/generations/1.manifest")).unwrap(),
        bound.to_hex()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn oversized_history_leaf_blocks_public_replay_and_publication() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-oversized-history-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let next = store.put(b"next").unwrap();
    index.publish(&store, 1, first).unwrap();

    let history = root.join("index/generations/1.manifest");
    let oversized = vec![b'a'; 129];
    fs::write(&history, &oversized).unwrap();

    assert_eq!(
        index.historical_manifest(1).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 2, next).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!root.join("index/generations/2.manifest").exists());
    assert_eq!(fs::read(history).unwrap(), oversized);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn oversized_active_pointer_blocks_public_replay_and_publication() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-oversized-active-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let next = store.put(b"next").unwrap();
    index.publish(&store, 1, first).unwrap();

    let pointer = root.join("index/active-generation");
    let oversized = vec![b'a'; 129];
    fs::write(&pointer, &oversized).unwrap();

    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 2, next).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!root.join("index/generations/2.manifest").exists());
    assert_eq!(fs::read(pointer).unwrap(), oversized);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn directory_substitution_at_active_pointer_is_rejected() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-directory-active-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let current = store.put(b"current").unwrap();
    let next = store.put(b"next").unwrap();
    index.publish(&store, 1, current).unwrap();

    let pointer = root.join("index/active-generation");
    let original_pointer = fs::read(&pointer).unwrap();
    fs::remove_file(&pointer).unwrap();
    fs::create_dir(&pointer).unwrap();

    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 2, next).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(!root.join("index/generations/2.manifest").exists());
    assert!(pointer.is_dir());

    // Removing the hostile directory must restore the ordinary publication path.
    fs::remove_dir(&pointer).unwrap();
    fs::write(&pointer, original_pointer).unwrap();
    assert_eq!(index.active_generation().unwrap(), (1, current));
    index.publish(&store, 2, next).unwrap();
    assert_eq!(index.active_generation().unwrap(), (2, next));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn directory_substitution_at_history_leaf_blocks_replay_and_recovers() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-directory-history-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let current = store.put(b"current").unwrap();
    let next = store.put(b"next").unwrap();
    index.publish(&store, 1, current).unwrap();

    let history = root.join("index/generations/1.manifest");
    let original = fs::read(&history).unwrap();
    fs::remove_file(&history).unwrap();
    fs::create_dir(&history).unwrap();

    assert_eq!(
        index.historical_manifest(1).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 2, next).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert!(history.is_dir());
    assert!(!root.join("index/generations/2.manifest").exists());

    fs::remove_dir(&history).unwrap();
    fs::write(&history, original).unwrap();
    assert_eq!(index.active_generation().unwrap(), (1, current));
    index.publish(&store, 2, next).unwrap();
    assert_eq!(index.active_generation().unwrap(), (2, next));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn noncanonical_active_pointer_framing_blocks_replay_and_publication() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-generation-active-framing-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let current = store.put(b"current").unwrap();
    let next = store.put(b"next").unwrap();
    index.publish(&store, 1, current).unwrap();
    let pointer = root.join("index/active-generation");
    let canonical = fs::read(&pointer).unwrap();

    for prefix in [b"\xef\xbb\xbf".as_slice(), b" ".as_slice(), b"+".as_slice()] {
        let mut malformed = prefix.to_vec();
        malformed.extend_from_slice(&canonical);
        fs::write(&pointer, &malformed).unwrap();
        assert_eq!(
            index.active_generation().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            index.publish(&store, 2, next).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert!(!root.join("index/generations/2.manifest").exists());
        assert_eq!(fs::read(&pointer).unwrap(), malformed);
    }
    fs::write(&pointer, canonical).unwrap();
    assert_eq!(index.active_generation().unwrap(), (1, current));
    // Restoring canonical framing must also restore the next publication path.
    index.publish(&store, 2, next).unwrap();
    assert_eq!(index.historical_manifest(1).unwrap(), current);
    assert_eq!(index.historical_manifest(2).unwrap(), next);
    assert_eq!(index.active_generation().unwrap(), (2, next));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_manifest_blob_cannot_publish_or_advance_active_pointer() {
    let root = fixture::private_temp_dir()
        .join(format!("formula-missing-manifest-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let other_store = BlobStore::new(root.join("other-store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"present").unwrap();
    let absent = other_store.put(b"not-in-authorized-store").unwrap();
    index.publish(&store, 1, first).unwrap();

    assert_eq!(
        index.publish(&store, 2, absent).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(!root.join("index/generations/2.manifest").exists());
    assert_eq!(index.historical_manifest(1).unwrap(), first);
    assert_eq!(index.active_generation().unwrap(), (1, first));

    // A rejected next generation must remain publishable once its blob arrives.
    let restored = store.put(b"not-in-authorized-store").unwrap();
    assert_eq!(restored, absent);
    index.publish(&store, 2, restored).unwrap();
    assert_eq!(index.historical_manifest(1).unwrap(), first);
    assert_eq!(index.historical_manifest(2).unwrap(), restored);
    assert_eq!(index.active_generation().unwrap(), (2, restored));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_manifest_blob_cannot_create_initial_generation() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-missing-initial-manifest-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let other_store = BlobStore::new(root.join("other-store"));
    let index = GenerationIndex::new(root.join("index"));
    let absent = other_store.put(b"not-in-authorized-store").unwrap();

    assert_eq!(
        index.publish(&store, 1, absent).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    assert!(!root.join("index/generations/1.manifest").exists());
    assert!(!root.join("index/active-generation").exists());

    // A failed first publication must remain retryable after its blob arrives.
    let restored = store.put(b"not-in-authorized-store").unwrap();
    assert_eq!(restored, absent);
    index.publish(&store, 1, restored).unwrap();
    assert_eq!(index.historical_manifest(1).unwrap(), restored);
    assert_eq!(index.active_generation().unwrap(), (1, restored));
    fs::remove_dir_all(root).unwrap();
}

// This child calls the real publish path; the opt-in feature terminates it
// after the durable history fsync and before the active pointer is replaced.
#[cfg(all(unix, feature = "publication-crash-test"))]
#[test]
fn real_publication_killpoint_child_helper() {
    let Ok(root) = std::env::var("FORMULA_REAL_KILLPOINT_ROOT") else {
        return;
    };
    let store = BlobStore::new(std::path::Path::new(&root).join("store"));
    let index = GenerationIndex::new(std::path::Path::new(&root).join("index"));
    let second = store.put(b"second").unwrap();
    index.publish(&store, 2, second).unwrap();
    panic!("publication killpoint failed to terminate child");
}

#[cfg(all(unix, feature = "publication-crash-test"))]
#[test]
fn real_history_to_pointer_killpoint_recovers_exact_generation() {
    use std::os::unix::process::ExitStatusExt;
    let root = fixture::private_temp_dir().join(format!(
        "formula-real-publication-killpoint-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    let first = store.put(b"first").unwrap();
    let second = store.put(b"second").unwrap();
    index.publish(&store, 1, first).unwrap();
    let pointer_before = fs::read(root.join("index/active-generation")).unwrap();

    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("real_publication_killpoint_child_helper")
        .env("FORMULA_REAL_KILLPOINT_ROOT", &root)
        .env("FORMULA_TEST_KILL_AFTER_HISTORY", "1")
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    // Recovery must be established from freshly opened store/index handles,
    // not from state retained by the parent test before the child died.
    drop(index);
    drop(store);
    let store = BlobStore::new(root.join("store"));
    let index = GenerationIndex::new(root.join("index"));
    assert_eq!(
        fs::read(root.join("index/active-generation")).unwrap(),
        pointer_before
    );
    assert_eq!(index.historical_manifest(2).unwrap(), second);
    // A recovered history record is insufficient if its content-addressed blob
    // cannot be reopened and verified after the publisher was killed.
    assert_eq!(store.get(second).unwrap(), b"second");
    assert_eq!(
        index.active_generation().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(
        index.publish(&store, 1, first).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    index.publish(&store, 2, second).unwrap();
    assert_eq!(
        index.verified_active_generation(&store).unwrap(),
        (2, second)
    );
    assert_eq!(index.historical_manifest(1).unwrap(), first);
    fs::remove_dir_all(root).unwrap();
}

// Keep the first-publication directory-ancestry scenario explicit: the index
// root and its generations child both begin absent beneath multiple parents.
// This exercises the exact fresh-tree path; it does not simulate power loss.
#[test]
fn first_publication_creates_nested_index_ancestry() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-index-first-publication-ancestry-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index_root = root.join("authority/nested/index");
    let index = GenerationIndex::new(index_root.clone());
    let manifest = store
        .put(b"first publication with absent index ancestry")
        .unwrap();

    assert!(!index_root.exists());
    index.publish(&store, 1, manifest).unwrap();

    assert!(index_root.join("generations/1.manifest").is_file());
    assert_eq!(index.active_generation().unwrap(), (1, manifest));
    fs::remove_dir_all(root).unwrap();
}

// Exercise the retry branch with a pre-existing immutable history entry and
// no active pointer. The successful retry must preserve that exact history
// binding before publishing the pointer. Directory-fsync ordering remains a
// source/qualification obligation, not a claim made by this fixture alone.
#[test]
fn existing_history_retry_publishes_only_matching_generation() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-index-existing-history-retry-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let store = BlobStore::new(root.join("store"));
    let index_root = root.join("index");
    let index = GenerationIndex::new(index_root.clone());
    let manifest = store
        .put(b"history already installed before retry")
        .unwrap();
    let generations = index_root.join("generations");
    fs::create_dir_all(&generations).unwrap();
    fs::write(generations.join("7.manifest"), manifest.to_hex()).unwrap();
    assert!(!index_root.join("active-generation").exists());

    index.publish(&store, 7, manifest).unwrap();

    assert_eq!(index.historical_manifest(7).unwrap(), manifest);
    assert_eq!(index.active_generation().unwrap(), (7, manifest));
    fs::remove_dir_all(root).unwrap();
}

// This child performs a real publication while the feature-gated library
// records completed sync/rename boundaries. The trace is diagnostic test
// instrumentation only; ordinary builds have no environment-driven hook.
#[cfg(all(unix, feature = "publication-crash-test"))]
#[test]
fn publication_trace_child_helper() {
    let (Ok(root), Ok(mode)) = (
        std::env::var("FORMULA_PUBLICATION_TRACE_ROOT"),
        std::env::var("FORMULA_PUBLICATION_TRACE_MODE"),
    ) else {
        return;
    };
    let root = std::path::PathBuf::from(root);
    let store = BlobStore::new(root.join("store"));
    let manifest = store.put(b"trace-boundary-manifest").unwrap();
    let index_root = root.join("authority/nested/index");
    if mode == "existing-history" {
        let generations = index_root.join("generations");
        fs::create_dir_all(&generations).unwrap();
        fs::write(generations.join("7.manifest"), manifest.to_hex()).unwrap();
        GenerationIndex::new(index_root)
            .publish(&store, 7, manifest)
            .unwrap();
    } else if mode == "retry-existing-history" {
        GenerationIndex::new(index_root)
            .publish(&store, 1, manifest)
            .unwrap();
    } else {
        GenerationIndex::new(index_root)
            .publish(&store, 1, manifest)
            .unwrap();
    }
}

#[cfg(all(unix, feature = "publication-crash-test"))]
fn run_publication_trace(mode: &str) -> (std::path::PathBuf, Vec<String>) {
    let root = fixture::private_temp_dir().join(format!(
        "formula-publication-trace-{mode}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let trace = root.join("events.log");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("publication_trace_child_helper")
        .env("FORMULA_PUBLICATION_TRACE_ROOT", &root)
        .env("FORMULA_PUBLICATION_TRACE_MODE", mode)
        .env("FORMULA_PUBLICATION_TRACE", &trace)
        .status()
        .unwrap();
    assert!(status.success(), "publication trace child failed: {status}");
    let events = fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    (root, events)
}

#[cfg(all(unix, feature = "publication-crash-test"))]
#[test]
fn fresh_nested_publication_syncs_each_parent_before_history_and_pointer() {
    let (root, events) = run_publication_trace("fresh");
    let index_root = root.join("authority/nested/index");
    let expected = [
        format!(
            "parent-sync:{}:{}",
            root.join("authority").display(),
            root.display()
        ),
        format!(
            "parent-sync:{}:{}",
            root.join("authority/nested").display(),
            root.join("authority").display()
        ),
        format!(
            "parent-sync:{}:{}",
            index_root.display(),
            root.join("authority/nested").display()
        ),
        format!(
            "parent-sync:{}:{}",
            index_root.join("generations").display(),
            index_root.display()
        ),
        "history-file-sync".to_owned(),
        "history-directory-sync".to_owned(),
        "pointer-file-sync".to_owned(),
        "pointer-rename".to_owned(),
        "pointer-directory-sync".to_owned(),
    ];
    let mut cursor = 0;
    for event in expected {
        let relative = events[cursor..]
            .iter()
            .position(|actual| actual == &event)
            .unwrap_or_else(|| panic!("missing/out-of-order event {event:?}: {events:?}"));
        cursor += relative + 1;
    }
    fs::remove_dir_all(root).unwrap();
}

#[cfg(all(unix, feature = "publication-crash-test"))]
#[test]
fn existing_history_retry_syncs_history_directory_before_pointer() {
    let (root, events) = run_publication_trace("existing-history");
    let index_root = root.join("authority/nested/index");
    let expected = [
        format!(
            "parent-sync:{}:{}",
            index_root.display(),
            root.join("authority/nested").display()
        ),
        format!(
            "parent-sync:{}:{}",
            index_root.join("generations").display(),
            index_root.display()
        ),
        "history-directory-sync".to_owned(),
        "pointer-file-sync".to_owned(),
        "pointer-rename".to_owned(),
        "pointer-directory-sync".to_owned(),
    ];
    let mut cursor = 0;
    for event in expected {
        let relative = events[cursor..]
            .iter()
            .position(|actual| actual == &event)
            .unwrap_or_else(|| panic!("missing/out-of-order event {event:?}: {events:?}"));
        cursor += relative + 1;
    }
    assert!(!events.iter().any(|event| event == "history-file-sync"));
    fs::remove_dir_all(root).unwrap();
}

#[cfg(all(unix, feature = "publication-crash-test"))]
#[test]
fn interrupted_after_history_install_retry_syncs_directory_before_pointer() {
    let root = fixture::private_temp_dir().join(format!(
        "formula-history-install-retry-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let trace = root.join("retry-events.log");
    let first = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("publication_trace_child_helper")
        .env("FORMULA_PUBLICATION_TRACE_ROOT", &root)
        .env("FORMULA_PUBLICATION_TRACE_MODE", "fresh")
        .env("FORMULA_PUBLICATION_TRACE", &trace)
        .env(
            "FORMULA_PUBLICATION_KILL_AT",
            "after-history-install-before-directory-sync",
        )
        .status()
        .unwrap();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(
        first.signal(),
        Some(libc::SIGKILL),
        "child did not receive SIGKILL at the intended boundary: {first}"
    );

    let index_root = root.join("authority/nested/index");
    let history = index_root.join("generations/1.manifest");
    let active = index_root.join("active-generation");
    assert!(
        history.is_file(),
        "history file should be installed before the killpoint"
    );
    assert!(
        !active.exists(),
        "active pointer must not be published before directory sync"
    );
    // Isolate the retry trace from the intentionally interrupted first attempt.
    fs::write(&trace, "").unwrap();

    let retry = std::process::Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("publication_trace_child_helper")
        .env("FORMULA_PUBLICATION_TRACE_ROOT", &root)
        .env("FORMULA_PUBLICATION_TRACE_MODE", "retry-existing-history")
        .env("FORMULA_PUBLICATION_TRACE", &trace)
        .status()
        .unwrap();
    assert!(retry.success(), "retry child failed: {retry}");

    let events = fs::read_to_string(&trace)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let expected = [
        "history-directory-sync",
        "pointer-file-sync",
        "pointer-rename",
        "pointer-directory-sync",
    ];
    let mut cursor = 0;
    for event in expected {
        let relative = events[cursor..]
            .iter()
            .position(|actual| actual == event)
            .unwrap_or_else(|| panic!("missing/out-of-order retry event {event:?}: {events:?}"));
        cursor += relative + 1;
    }
    assert!(!events.iter().any(|event| event == "history-file-sync"));
    assert!(
        active.is_file(),
        "retry should publish the active pointer after syncing history"
    );
    fs::remove_dir_all(root).unwrap();
}
