use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use fixpack_core::{
    analyze_spark, analyze_spark_with_options, HotspotSource, ImportError, LoadOptions,
    SparkPlatformType,
};
use zip::write::SimpleFileOptions;

const PROFILE_LIMIT_BYTES: u64 = 50 * 1024 * 1024;

// Mirrors the real full JSON export shape: each thread owns a flat node pool
// in `threads[].children`, and `methodSources`/`lineSources`/`classSources`
// resolve mixin-injected methods and lines on vanilla classes to mods.
const FULL_PROFILE: &str = r#"{
  "type": "sampler",
  "metadata": {
    "user": {"type": 1, "name": "secret-user", "uniqueId": "00000000-0000-0000-0000-000000000000"},
    "startTime": 1000,
    "endTime": 5000,
    "interval": 4000,
    "numberOfTicks": 100,
    "platform": {
      "type": 0,
      "name": "NeoForge",
      "version": "21.1.0",
      "minecraftVersion": "1.21.1",
      "sparkVersion": 2,
      "brand": "NeoForge"
    },
    "platformStatistics": {
      "memory": {"heap": {"used": 100, "committed": 200, "init": 0, "max": 300}},
      "tps": {"last1m": 19.5, "last5m": 18.0, "last15m": 17.0, "gameTargetTps": 20},
      "mspt": {
        "last1m": {"mean": 10.5, "max": 50.0, "min": 1.0, "median": 8.0, "percentile95": 25.0},
        "last5m": {"mean": 12.0, "max": 60.0, "min": 1.5, "median": 9.0, "percentile95": 30.0},
        "gameMaxIdealMspt": 50
      }
    },
    "sources": {
      "testmod": {"name": "Test Mod", "version": "1.0.0"},
      "methodmod": {"name": "Method Mod", "version": "2.0.0"},
      "neoforge": {"name": "NeoForge", "version": "21.1.0"}
    },
    "serverConfigurations": {"secret": "value"},
    "systemStatistics": {"java": {"vmArgs": "-Dsecret"}}
  },
  "threads": [
    {
      "name": "Server thread",
      "times": [100.0, 100.0],
      "childrenRefs": [0],
      "children": [
        {"className": "net.minecraft.server.MinecraftServer", "methodName": "run", "methodDesc": "()V", "lineNumber": 1, "times": [100.0, 100.0], "childrenRefs": [1, 2, 3, 4]},
        {"className": "com.example.mod.FastCar", "methodName": "compute", "methodDesc": "()V", "lineNumber": 42, "times": [50.0, 50.0], "childrenRefs": []},
        {"className": "java.lang.Thread", "methodName": "sleep", "methodDesc": "", "lineNumber": 0, "times": [25.0, 25.0], "childrenRefs": []},
        {"className": "net.minecraft.world.level.Level", "methodName": "tick", "methodDesc": "()V", "lineNumber": 20, "times": [20.0, 20.0], "childrenRefs": []},
        {"className": "net.minecraft.world.level.Level", "methodName": "getBlock", "methodDesc": "()V", "lineNumber": 21, "times": [5.0, 5.0], "childrenRefs": []}
      ]
    },
    {
      "name": "Render thread",
      "times": [50.0, 60.0],
      "childrenRefs": [0],
      "children": [
        {"className": "net.minecraft.client.renderer.LevelRenderer", "methodName": "renderLine", "methodDesc": "()V", "lineNumber": 500, "times": [50.0, 60.0], "childrenRefs": [1, 2, 3, 5, 6]},
        {"className": "com.example.mod.LambdaRenderer$$Lambda/0x1", "methodName": "run", "methodDesc": "", "lineNumber": 0, "times": [20.0, 20.0], "childrenRefs": [4]},
        {"className": "java.util.concurrent.locks.LockSupport", "methodName": "parkNanos", "methodDesc": "", "lineNumber": 0, "times": [10.0, 10.0], "childrenRefs": []},
        {"className": "com.example.mod.Helper$$Lambda/0x0000000000000001", "methodName": "work", "methodDesc": "()V", "lineNumber": 7, "times": [10.0, 10.0], "childrenRefs": []},
        {"className": "com.example.mod.FastCar", "methodName": "other", "methodDesc": "()V", "lineNumber": 8, "times": [10.0, 10.0], "childrenRefs": []},
        {"className": "net.neoforged.fml.ModLoader", "methodName": "dispatch", "methodDesc": "()V", "lineNumber": 9, "times": [5.0, 5.0], "childrenRefs": []},
        {"className": "java.util.ArrayList", "methodName": "get", "methodDesc": "()V", "lineNumber": 10, "times": [5.0, 5.0], "childrenRefs": []}
      ]
    }
  ],
  "methodSources": {
    "net.minecraft.world.level.Level;getBlock;()V": "methodmod"
  },
  "lineSources": {
    "net.minecraft.client.renderer.LevelRenderer;500": "testmod"
  },
  "classSources": {
    "com.example.mod.FastCar": "testmod",
    "com.example.mod.Helper$$Lambda/0x0000000000000001": "testmod",
    "com.example.mod.LambdaRenderer": "testmod"
  },
  "timeWindows": [100, 200],
  "timeWindowStatistics": {
    "100": {"ticks": 40, "tps": 19.9, "msptMedian": 9.0, "msptMax": 45.0, "cpuProcess": 0.5, "cpuSystem": 0.6, "duration": 2000},
    "200": {"ticks": 60, "tps": 19.8, "msptMedian": 10.0, "msptMax": 50.0, "cpuProcess": 0.4, "cpuSystem": 0.5, "duration": 3000}
  }
}"#;

fn write_profile(dir: &Path, name: &str, content: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    fs::write(&path, content).unwrap();
    path
}

fn jar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn write_fabric_instance(dir: &Path, mod_id: &str) {
    fs::create_dir_all(dir.join("minecraft/mods")).unwrap();
    fs::write(
        dir.join("mmc-pack.json"),
        r#"{"formatVersion": 1, "components": [{"uid": "net.minecraft", "version": "1.21.1"}, {"uid": "net.fabricmc.fabric-loader", "version": "0.16.10"}]}"#,
    )
    .unwrap();
    let metadata = format!(r#"{{"id":"{mod_id}","name":"{mod_id}","version":"1.0.0"}}"#);
    fs::write(
        dir.join("minecraft/mods/mod.jar"),
        jar_bytes(&[("fabric.mod.json", metadata.as_bytes())]),
    )
    .unwrap();
}

fn write_bundled_fabric_instance(dir: &Path, outer_id: &str, nested_id: &str) {
    fs::create_dir_all(dir.join("minecraft/mods")).unwrap();
    fs::write(
        dir.join("mmc-pack.json"),
        r#"{"formatVersion": 1, "components": [{"uid": "net.minecraft", "version": "1.21.1"}, {"uid": "net.fabricmc.fabric-loader", "version": "0.16.10"}]}"#,
    )
    .unwrap();
    let nested_metadata = format!(r#"{{"id":"{nested_id}","name":"Nested","version":"1.0.0"}}"#);
    let nested = jar_bytes(&[("fabric.mod.json", nested_metadata.as_bytes())]);
    let nested_path = format!("META-INF/jars/{nested_id}.jar");
    let outer_metadata = format!(
        r#"{{"id":"{outer_id}","name":"Outer","version":"1.0.0","jars":[{{"file":"{nested_path}"}}]}}"#
    );
    let outer = jar_bytes(&[
        ("fabric.mod.json", outer_metadata.as_bytes()),
        (&nested_path, &nested),
    ]);
    fs::write(dir.join("minecraft/mods/outer.jar"), outer).unwrap();
}

fn spark_error(result: Result<impl std::fmt::Debug, ImportError>) -> String {
    match result {
        Ok(value) => panic!("expected error, got {value:?}"),
        Err(ImportError::Spark(message)) => message,
        Err(other) => panic!("expected ImportError::Spark, got {other:?}"),
    }
}

#[test]
fn full_profile_summary_aggregates_hotspots_sources_and_sleeping_frames() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_profile(temp.path(), "profile.json", FULL_PROFILE.as_bytes());
    let summary = analyze_spark(&path, None).unwrap();

    assert_eq!(summary.platform.platform_type, SparkPlatformType::Server);
    assert_eq!(summary.platform.name.as_deref(), Some("NeoForge"));
    assert_eq!(
        summary.platform.minecraft_version.as_deref(),
        Some("1.21.1")
    );
    assert_eq!(summary.platform.spark_version, Some(2));
    assert_eq!(summary.platform.brand.as_deref(), Some("NeoForge"));
    assert_eq!(summary.start_time, Some(1000));
    assert_eq!(summary.end_time, Some(5000));
    assert_eq!(summary.duration_ms, Some(4000));
    assert_eq!(summary.interval, Some(4000));
    assert_eq!(summary.number_of_ticks, Some(100));
    let tps = summary.tps.as_ref().unwrap();
    assert_eq!(tps.last_1m, Some(19.5));
    assert_eq!(tps.last_5m, Some(18.0));
    let mspt = summary.mspt.as_ref().unwrap();
    assert_eq!(mspt.last_1m.as_ref().unwrap().mean, Some(10.5));
    let memory = summary.memory.as_ref().unwrap();
    assert_eq!(memory.heap_used, Some(100));
    assert_eq!(memory.heap_max, Some(300));

    let threads: Vec<(&str, f64)> = summary
        .threads
        .iter()
        .map(|thread| (thread.name.as_str(), thread.total_ms))
        .collect();
    assert_eq!(
        threads,
        vec![("Server thread", 200.0), ("Render thread", 110.0)]
    );

    assert_eq!(summary.windows.len(), 2);
    assert_eq!(summary.windows[0].window, 100);
    assert_eq!(summary.windows[0].ticks, Some(40));
    assert_eq!(summary.windows[0].tps, Some(19.9));
    assert_eq!(summary.windows[0].mspt_median, Some(9.0));
    assert_eq!(summary.windows[1].window, 200);
    assert_eq!(summary.windows[1].duration_ms, Some(3000));

    // 9 non-sleeping nodes remain; sleep/park frames are filtered out.
    assert_eq!(summary.hotspots.len(), 9);
    assert!(summary
        .hotspots
        .iter()
        .all(|hotspot| hotspot.class_name != "java.lang.Thread"
            && hotspot.class_name != "java.util.concurrent.locks.LockSupport"));

    let fast_car = summary
        .hotspots
        .iter()
        .find(|hotspot| {
            hotspot.class_name == "com.example.mod.FastCar" && hotspot.method_name == "compute"
        })
        .unwrap();
    assert_eq!(fast_car.line_number, Some(42));
    assert_eq!(
        fast_car.source,
        HotspotSource::Mod {
            id: "testmod".to_string(),
            label: "Test Mod".to_string()
        }
    );
    assert_eq!(fast_car.self_ms, 100.0);
    assert_eq!(fast_car.total_ms, 100.0);
    assert_eq!(fast_car.percent, 32.26);

    // lineSources on a vanilla class attributes the mixin frame to the mod.
    let line_source = summary
        .hotspots
        .iter()
        .find(|hotspot| hotspot.class_name == "net.minecraft.client.renderer.LevelRenderer")
        .unwrap();
    assert_eq!(line_source.line_number, Some(500));
    assert_eq!(
        line_source.source,
        HotspotSource::Mod {
            id: "testmod".to_string(),
            label: "Test Mod".to_string()
        }
    );
    assert_eq!(line_source.self_ms, 10.0);
    assert_eq!(line_source.total_ms, 110.0);

    // methodSources on a vanilla class wins before class/prefix fallback.
    let method_source = summary
        .hotspots
        .iter()
        .find(|hotspot| {
            hotspot.class_name == "net.minecraft.world.level.Level"
                && hotspot.method_name == "getBlock"
        })
        .unwrap();
    assert_eq!(
        method_source.source,
        HotspotSource::Mod {
            id: "methodmod".to_string(),
            label: "Method Mod".to_string()
        }
    );
    assert_eq!(method_source.self_ms, 10.0);

    // Vanilla prefix fallback still works when no source matches.
    let vanilla = summary
        .hotspots
        .iter()
        .find(|hotspot| {
            hotspot.class_name == "net.minecraft.world.level.Level" && hotspot.method_name == "tick"
        })
        .unwrap();
    assert_eq!(vanilla.source, HotspotSource::Vanilla);
    assert_eq!(vanilla.self_ms, 40.0);
    assert_eq!(vanilla.percent, 12.9);

    // Lambda suffix stripping for classSources (no full lambda entry).
    let lambda = summary
        .hotspots
        .iter()
        .find(|hotspot| hotspot.class_name.contains("LambdaRenderer"))
        .unwrap();
    assert_eq!(
        lambda.class_name,
        "com.example.mod.LambdaRenderer$$Lambda/0x1"
    );
    assert_eq!(lambda.line_number, None);
    assert_eq!(
        lambda.source,
        HotspotSource::Mod {
            id: "testmod".to_string(),
            label: "Test Mod".to_string()
        }
    );
    assert_eq!(lambda.self_ms, 20.0);
    assert_eq!(lambda.total_ms, 40.0);
    assert_eq!(lambda.percent, 6.45);

    // Full lambda class key from classSources (real export style).
    let direct_lambda = summary
        .hotspots
        .iter()
        .find(|hotspot| hotspot.class_name.contains("Helper$$Lambda"))
        .unwrap();
    assert_eq!(
        direct_lambda.source,
        HotspotSource::Mod {
            id: "testmod".to_string(),
            label: "Test Mod".to_string()
        }
    );

    let loader = summary
        .hotspots
        .iter()
        .find(|hotspot| hotspot.class_name == "net.neoforged.fml.ModLoader")
        .unwrap();
    assert_eq!(loader.source, HotspotSource::Loader);

    let system = summary
        .hotspots
        .iter()
        .find(|hotspot| hotspot.class_name == "java.util.ArrayList")
        .unwrap();
    assert_eq!(system.source, HotspotSource::System);

    let testmod_share = summary
        .mod_share
        .iter()
        .find(|share| share.source_id == "testmod")
        .unwrap();
    assert_eq!(testmod_share.name.as_deref(), Some("Test Mod"));
    assert_eq!(testmod_share.total_self_ms, 170.0);
    assert_eq!(testmod_share.percent, 54.84);
    let minecraft_share = summary
        .mod_share
        .iter()
        .find(|share| share.source_id == "minecraft")
        .unwrap();
    assert_eq!(minecraft_share.total_self_ms, 40.0);
    assert_eq!(minecraft_share.percent, 12.9);
    for source_id in ["methodmod", "loader", "system"] {
        let share = summary
            .mod_share
            .iter()
            .find(|share| share.source_id == source_id)
            .unwrap_or_else(|| panic!("missing share {source_id}"));
        assert_eq!(share.total_self_ms, 10.0, "share {source_id}");
    }
    assert!(summary.correlated_mods.is_empty());

    // Privacy: summary serialization must not expose user/credentials/configs.
    let serialized = serde_json::to_string(&summary).unwrap();
    for secret in [
        "secret-user",
        "uniqueId",
        "serverConfigurations",
        "vmArgs",
        "secret",
    ] {
        assert!(
            !serialized.contains(secret),
            "summary leaked {secret}: {serialized}"
        );
    }
}

#[test]
fn lite_export_is_rejected_with_full_export_hint() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_profile(
        temp.path(),
        "lite.json",
        br#"{"type":"sampler","metadata":{"platform":{"sparkVersion":2}}}"#,
    );
    let message = spark_error(analyze_spark(&path, None));
    assert!(message.contains("полный экспорт"), "got {message}");
    assert!(message.contains("&full=1"), "got {message}");
}

#[test]
fn sparkprofile_binary_is_rejected_with_json_hint() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_profile(
        temp.path(),
        "profile.sparkprofile",
        &[0x0a, 0xc3, 0xd3, 0x05, 0x00, 0x01],
    );
    let message = spark_error(analyze_spark(&path, None));
    assert!(message.contains(".sparkprofile"), "got {message}");
    assert!(
        message.to_lowercase().contains("экспортируйте json"),
        "got {message}"
    );
}

#[test]
fn broken_json_reports_position_and_fragment() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_profile(
        temp.path(),
        "broken.json",
        br#"{"type":"sampler","metadata":{"startTime":"#,
    );
    let message = spark_error(analyze_spark(&path, None));
    assert!(message.contains("строка"), "got {message}");
    assert!(message.contains("фрагмент"), "got {message}");
}

#[test]
fn heap_profile_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_profile(
        temp.path(),
        "heap.json",
        br#"{"type":"heap","metadata":{}}"#,
    );
    let message = spark_error(analyze_spark(&path, None));
    assert!(message.contains("heap"), "got {message}");
    assert!(message.contains("не поддерживается"), "got {message}");
}

#[test]
fn empty_file_is_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_profile(temp.path(), "empty.json", b"");
    let message = spark_error(analyze_spark(&path, None));
    assert!(message.contains("пуст"), "got {message}");
}

#[test]
fn gzip_and_old_spark_version_are_rejected() {
    let temp = tempfile::tempdir().unwrap();
    let gzip = write_profile(temp.path(), "old.json.gz", &[0x1f, 0x8b, 0x08, 0x00]);
    let message = spark_error(analyze_spark(&gzip, None));
    assert!(message.contains("gzip"), "got {message}");

    let old = write_profile(
        temp.path(),
        "old.json",
        br#"{"type":"sampler","metadata":{"platform":{"sparkVersion":1}},"threads":[]}"#,
    );
    let message = spark_error(analyze_spark(&old, None));
    assert!(message.contains("устарел"), "got {message}");
}

#[test]
fn size_limit_rejects_over_50_mib_and_accepts_exact_limit() {
    let temp = tempfile::tempdir().unwrap();
    let over = temp.path().join("over.json");
    let file = fs::File::create(&over).unwrap();
    file.set_len(PROFILE_LIMIT_BYTES + 1).unwrap();
    drop(file);
    let message = spark_error(analyze_spark(&over, None));
    assert!(message.contains("слишком большой"), "got {message}");

    // Exactly at the limit passes the size check and fails later as empty/binary content.
    let exact = temp.path().join("exact.json");
    let file = fs::File::create(&exact).unwrap();
    file.set_len(PROFILE_LIMIT_BYTES).unwrap();
    drop(file);
    let message = spark_error(analyze_spark(&exact, None));
    assert!(
        !message.contains("слишком большой"),
        "unexpected size error: {message}"
    );
}

#[test]
fn analyze_spark_with_instance_correlates_mod_ids() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_profile(temp.path(), "profile.json", FULL_PROFILE.as_bytes());
    let instance = temp.path().join("Instance");
    write_fabric_instance(&instance, "testmod");

    let summary =
        analyze_spark_with_options(&path, Some(&instance), LoadOptions::default()).unwrap();
    assert_eq!(summary.correlated_mods, vec!["testmod"]);
}

#[test]
fn analyze_spark_with_instance_correlates_bundled_mod_ids() {
    let temp = tempfile::tempdir().unwrap();
    let path = write_profile(temp.path(), "profile.json", FULL_PROFILE.as_bytes());
    let instance = temp.path().join("Bundled");
    write_bundled_fabric_instance(&instance, "outermod", "testmod");

    let summary = analyze_spark(&path, Some(&instance)).unwrap();
    assert_eq!(summary.correlated_mods, vec!["testmod"]);
}
