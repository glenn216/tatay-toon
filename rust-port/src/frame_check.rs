use regex::Regex;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const SW: usize = 135;
const SH: usize = 240;
const FPS: f64 = 30.0;

#[derive(Debug)]
struct Options {
    chapter: u64,
    video: Option<PathBuf>,
    info: Option<PathBuf>,
    plan: PathBuf,
    words: Option<PathBuf>,
    vo: Option<PathBuf>,
    first: usize,
    spike: f32,
    ratio: f32,
    dark: f32,
    dark_run: usize,
    bright: f32,
    safe: (f32, f32, f32),
    silence_db: f32,
    cue_tol: f64,
}

pub fn run(args: &[String]) -> i32 {
    match parse_options(args).and_then(check) {
        Ok(report) => {
            print_report(&report);
            if report.fails.is_empty() {
                0
            } else {
                1
            }
        }
        Err(error) => {
            eprintln!("{error}");
            2
        }
    }
}

struct Report {
    chapter: u64,
    frames: usize,
    total: usize,
    first: usize,
    captions: usize,
    cuts: Vec<usize>,
    cut_source: String,
    dissolves: usize,
    kicks: Vec<usize>,
    mean: f32,
    min: f32,
    max: f32,
    largest_diff: f32,
    warnings: Vec<String>,
    fails: HashMap<String, Vec<String>>,
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let chapter = args
        .first()
        .ok_or_else(|| "usage: frame-check <chapter> [options]".to_string())?
        .parse()
        .map_err(|_| "chapter must be a positive integer".to_string())?;
    if chapter == 0 {
        return Err("chapter must be a positive integer".into());
    }
    let mut options = Options {
        chapter,
        video: None,
        info: None,
        plan: env::current_dir()
            .map_err(|error| error.to_string())?
            .join("SHOT-PLAN.md"),
        words: None,
        vo: None,
        first: 0,
        spike: 0.07,
        ratio: 3.0,
        dark: 0.45,
        dark_run: 15,
        bright: 0.8,
        safe: (40.0, 200.0, 320.0),
        silence_db: -32.0,
        cue_tol: 0.1,
    };
    let mut index = 1;
    while index < args.len() {
        let value = |index: &mut usize| -> Result<String, String> {
            *index += 1;
            args.get(*index)
                .cloned()
                .ok_or_else(|| format!("missing value for {}", args[*index - 1]))
        };
        match args[index].as_str() {
            "--video" => options.video = Some(value(&mut index)?.into()),
            "--info" => options.info = Some(value(&mut index)?.into()),
            "--plan" => options.plan = value(&mut index)?.into(),
            "--words" => options.words = Some(value(&mut index)?.into()),
            "--vo" => options.vo = Some(value(&mut index)?.into()),
            "--first" => {
                options.first = value(&mut index)?
                    .parse()
                    .map_err(|_| "invalid --first".to_string())?
            }
            "--spike" => {
                options.spike = value(&mut index)?
                    .parse()
                    .map_err(|_| "invalid --spike".to_string())?
            }
            "--ratio" => {
                options.ratio = value(&mut index)?
                    .parse()
                    .map_err(|_| "invalid --ratio".to_string())?
            }
            "--dark" => {
                options.dark = value(&mut index)?
                    .parse()
                    .map_err(|_| "invalid --dark".to_string())?
            }
            "--dark-run" => {
                options.dark_run = value(&mut index)?
                    .parse()
                    .map_err(|_| "invalid --dark-run".to_string())?
            }
            "--bright" => {
                options.bright = value(&mut index)?
                    .parse()
                    .map_err(|_| "invalid --bright".to_string())?
            }
            "--safe" => {
                let values: Vec<f32> = value(&mut index)?
                    .split(',')
                    .map(|part| part.parse().map_err(|_| "invalid --safe".to_string()))
                    .collect::<Result<_, _>>()?;
                if values.len() != 3 {
                    return Err("--safe requires side,top,bottom".into());
                }
                options.safe = (values[0], values[1], values[2]);
            }
            "--silence-db" => {
                options.silence_db = value(&mut index)?
                    .parse()
                    .map_err(|_| "invalid --silence-db".to_string())?
            }
            "--cue-tol" => {
                options.cue_tol = value(&mut index)?
                    .parse()
                    .map_err(|_| "invalid --cue-tol".to_string())?
            }
            option => return Err(format!("unknown option: {option}")),
        }
        index += 1;
    }
    Ok(options)
}

fn check(options: Options) -> Result<Report, String> {
    let cwd = env::current_dir().map_err(|error| error.to_string())?;
    let nn = format!("{:02}", options.chapter);
    let video = options
        .video
        .clone()
        .unwrap_or_else(|| cwd.join(format!("render/ch{nn}-picture.mp4")));
    if !video.is_file() {
        return Err(format!("frame_check: no video {}", video.display()));
    }
    let info = load_info(&options, &cwd)?;
    let width = json_usize(&info, "W").unwrap_or(1080);
    let height = json_usize(&info, "H").unwrap_or(1920);
    let first_frame = json_usize(&info, "f0").ok_or("chapter info is missing f0")?;
    let total = json_usize(&info, "total").ok_or("chapter info is missing total")?;
    let shots = info["shots"].as_array().cloned().unwrap_or_default();
    let (cuts, cut_source) = allowed_cuts(&info, &shots, &options.plan)?;
    let kicks = allowed_kicks(&info, &cwd, options.chapter)?;
    let dissolves = json_pairs(&info["dissolves"]);
    let allowed = allowed_frames(&cuts, &kicks, &dissolves);
    let (means, diffs, skips) = decode_luma(&video)?;
    let mut fails = HashMap::new();
    let mut warnings = Vec::new();

    let mut spikes = Vec::new();
    for index in 1..means.len() {
        if diffs[index] <= options.spike || allowed.contains(&(index + options.first)) {
            continue;
        }
        let start = index.saturating_sub(5).max(1);
        let end = (index + 5).min(diffs.len().saturating_sub(1));
        let neighbours: Vec<f32> = (start..=end)
            .filter(|candidate| *candidate != index)
            .map(|candidate| diffs[candidate])
            .collect();
        let calm = median(&neighbours);
        if diffs[index] > options.ratio * calm.max(0.001) {
            spikes.push(format!(
                "{} ({:.3} vs {:.3})",
                index + options.first,
                diffs[index],
                calm
            ));
        } else if index + 1 < diffs.len()
            && diffs[index + 1] > options.spike
            && !allowed.contains(&(index + 1 + options.first))
        {
            let skip = skips[index];
            if skip < 0.5 * diffs[index].min(diffs[index + 1]) {
                spikes.push(format!(
                    "{} pop ({:.3}/{:.3}, neighbours {:.3})",
                    index + options.first,
                    diffs[index],
                    diffs[index + 1],
                    skip
                ));
            }
        }
    }
    if !spikes.is_empty() {
        fails.insert("spike".into(), spikes);
    }

    let luma_mean = means.iter().sum::<f32>() / means.len().max(1) as f32;
    let over: Vec<_> = means
        .iter()
        .enumerate()
        .filter_map(|(index, value)| (*value > options.bright).then_some(index + options.first))
        .collect();
    if !over.is_empty() {
        fails.insert(
            "bright".into(),
            vec![format!(
                "over {}: {}{}",
                options.bright,
                join_numbers(&over[..over.len().min(20)]),
                if over.len() > 20 { " ..." } else { "" }
            )],
        );
    }
    let mut dark_runs = Vec::new();
    let mut start = None;
    for (index, value) in means.iter().copied().chain([1.0]).enumerate() {
        if value < options.dark && start.is_none() {
            start = Some(index);
        } else if value >= options.dark {
            if let Some(begin) = start.take() {
                if index - begin >= options.dark_run {
                    let minimum = means[begin..index]
                        .iter()
                        .copied()
                        .fold(f32::INFINITY, f32::min);
                    dark_runs.push(format!(
                        "dark {}-{} ({} frames, min {:.3})",
                        begin + options.first,
                        index - 1 + options.first,
                        index - begin,
                        minimum
                    ));
                }
            }
        }
    }
    if !dark_runs.is_empty() {
        fails.entry("bright".into()).or_default().extend(dark_runs);
    }

    let (side, top, bottom) = options.safe;
    let mx = side * width as f32 / 1080.0;
    let top = top * height as f32 / 1920.0;
    let bottom = bottom * height as f32 / 1920.0;
    let captions = info["captions"].as_array();
    match captions {
        None => {
            fails.insert(
                "caption".into(),
                vec!["no caption boxes in chapter export".into()],
            );
        }
        Some(captions) => {
            for caption in captions {
                let bad = [
                    ("left", json_f32(caption, "x0") >= Some(mx)),
                    ("right", json_f32(caption, "x1") <= Some(width as f32 - mx)),
                    ("top", json_f32(caption, "y0") >= Some(top)),
                    (
                        "bottom",
                        json_f32(caption, "y1") <= Some(height as f32 - bottom),
                    ),
                ];
                let bad: Vec<_> = bad
                    .iter()
                    .filter_map(|(name, ok)| (!ok).then_some(*name))
                    .collect();
                if !bad.is_empty() {
                    let a = json_f32(caption, "a").unwrap_or(0.0) as f64;
                    let b = json_f32(caption, "b").unwrap_or(0.0) as f64;
                    let text = caption["text"].as_str().unwrap_or("");
                    let band = caption["band"].as_str().unwrap_or("");
                    fails.entry("caption".into()).or_default().push(format!(
                        "{}-{} \"{}\" {} x{}-{} y{}-{} off {}",
                        (a * FPS).round(),
                        (b * FPS).round() as i32 - 1,
                        text,
                        band,
                        json_f32(caption, "x0").unwrap_or_default(),
                        json_f32(caption, "x1").unwrap_or_default(),
                        json_f32(caption, "y0").unwrap_or_default(),
                        json_f32(caption, "y1").unwrap_or_default(),
                        bad.join("/")
                    ));
                }
            }
        }
    }

    if let Some(words_path) = words_path(&options, &cwd)? {
        let caption_slice = captions.map_or(&[][..], |items| items.as_slice());
        cue_check(
            caption_slice,
            &words_path,
            CueOptions {
                vo: options.vo.as_deref(),
                silence_db: options.silence_db,
                f0: first_frame,
                total,
                tolerance: options.cue_tol,
            },
            &mut fails,
            &mut warnings,
        )?;
    }

    let largest_diff = diffs
        .iter()
        .enumerate()
        .filter(|(index, _)| !allowed.contains(&(*index + options.first)))
        .map(|(_, value)| *value)
        .fold(0.0, f32::max);
    if means.len() != total.saturating_sub(options.first) && options.first == 0 {
        fails.entry("frames".into()).or_default().push(format!(
            "video has {} frames, chapter TOTAL is {total}",
            means.len()
        ));
    }
    Ok(Report {
        chapter: options.chapter,
        frames: means.len(),
        total,
        first: options.first,
        captions: captions.map_or(0, |items| items.len()),
        cuts,
        cut_source,
        dissolves: dissolves.len(),
        kicks,
        mean: luma_mean,
        min: means.iter().copied().fold(f32::INFINITY, f32::min),
        max: means.iter().copied().fold(f32::NEG_INFINITY, f32::max),
        largest_diff,
        warnings,
        fails,
    })
}

fn load_info(options: &Options, cwd: &Path) -> Result<Value, String> {
    if let Some(path) = &options.info {
        return read_json(path);
    }
    let root = find_root(cwd).ok_or("could not find repository root for chinfo.mjs")?;
    let output = Command::new("node")
        .arg(root.join("tools/chinfo.mjs"))
        .args([options.chapter.to_string(), "--captions".into()])
        .current_dir(cwd)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "frame_check: chapter did not load:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|error| format!("invalid chapter info: {error}"))
}

type LumaData = (Vec<f32>, Vec<f32>, Vec<f32>);

fn decode_luma(video: &Path) -> Result<LumaData, String> {
    let output = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-i",
            &video.to_string_lossy(),
            "-vf",
            "scale=135:240:flags=area,format=yuv420p,extractplanes=y",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() || output.stdout.is_empty() {
        return Err(format!(
            "frame_check: could not decode {}\n{}",
            video.display(),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let size = SW * SH;
    if output.stdout.len() % size != 0 {
        return Err(format!(
            "frame_check: invalid raw frame output for {}",
            video.display()
        ));
    }
    let frames: Vec<&[u8]> = output.stdout.chunks_exact(size).collect();
    let means: Vec<f32> = frames
        .iter()
        .map(|frame| frame.iter().map(|value| *value as f32 / 255.0).sum::<f32>() / size as f32)
        .collect();
    let mut diffs = vec![0.0];
    let mut skips = vec![0.0; frames.len()];
    for index in 1..frames.len() {
        diffs.push(frame_difference_bytes(frames[index], frames[index - 1]));
        if index + 1 < frames.len() {
            skips[index] = frame_difference_bytes(frames[index + 1], frames[index - 1]);
        }
    }
    Ok((means, diffs, skips))
}

fn frame_difference_bytes(a: &[u8], b: &[u8]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(left, right)| (*left as f32 - *right as f32).abs() / 255.0)
        .sum::<f32>()
        / a.len() as f32
}

fn allowed_cuts(
    info: &Value,
    shots: &[Value],
    plan: &Path,
) -> Result<(Vec<usize>, String), String> {
    let mut cuts = json_numbers(&info["cuts"]);
    if !cuts.is_empty() {
        return Ok((cuts, "chapter HARD_CUTS".into()));
    }
    if plan.is_file() {
        let text = fs::read_to_string(plan).map_err(|error| error.to_string())?;
        let ids: HashSet<String> = text
            .lines()
            .filter_map(|line| {
                if line.starts_with('|') && line.contains("HARD CUT") {
                    line.split('|').nth(1).map(|value| value.trim().to_string())
                } else {
                    None
                }
            })
            .collect();
        cuts = shots
            .iter()
            .filter(|shot| ids.contains(shot["id"].as_str().unwrap_or("")))
            .filter_map(|shot| json_usize(shot, "a"))
            .collect();
        return Ok((cuts, format!("plan {}", plan.display())));
    }
    Ok((Vec::new(), String::new()))
}

fn allowed_kicks(info: &Value, cwd: &Path, chapter: u64) -> Result<Vec<usize>, String> {
    let mut kicks: Vec<usize> = info["kicks"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_u64().or_else(|| item["f"].as_u64()))
        .map(|value| value as usize)
        .collect();
    if kicks.is_empty() {
        let source = cwd.join(format!("chapters/ch{chapter:02}.js"));
        if source.is_file() {
            let text = fs::read_to_string(source).map_err(|error| error.to_string())?;
            let blocks = Regex::new(r"(?s)KICKS\s*=\s*\[(.*?)\]\s*;").unwrap();
            let frame = Regex::new(r"f\s*:\s*(\d+)").unwrap();
            for block in blocks.captures_iter(&text) {
                kicks.extend(
                    frame
                        .captures_iter(&block[1])
                        .filter_map(|capture| capture[1].parse::<usize>().ok()),
                );
            }
        }
    }
    Ok(kicks)
}

fn allowed_frames(cuts: &[usize], kicks: &[usize], dissolves: &[(usize, usize)]) -> HashSet<usize> {
    let mut allowed = HashSet::new();
    for cut in cuts {
        allowed.extend([*cut, cut + 1]);
    }
    for kick in kicks {
        allowed.extend(kick.saturating_sub(1)..=kick + 3);
    }
    for (start, end) in dissolves {
        allowed.extend(*start..=*end + 1);
    }
    allowed
}

struct CueOptions<'a> {
    vo: Option<&'a Path>,
    silence_db: f32,
    f0: usize,
    total: usize,
    tolerance: f64,
}

fn cue_check(
    captions: &[Value],
    words_path: &Path,
    options: CueOptions<'_>,
    fails: &mut HashMap<String, Vec<String>>,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    let words_json = read_json(words_path)?;
    let t0 = options.f0 as f64 / FPS;
    let t1 = (options.f0 + options.total) as f64 / FPS;
    let words: Vec<Word> = words_json["words"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Word::from_value)
        .filter(|word| {
            word.start >= t0 - 0.05 && word.start < t1 + 0.05 && !word.word.starts_with('[')
        })
        .collect();
    let silence = if let Some(path) = options.vo {
        match silence_windows(path, options.silence_db) {
            Ok(value) => Some(value),
            Err(error) => {
                warnings.push(format!("could not read --vo {}: {error}", path.display()));
                None
            }
        }
    } else {
        None
    };
    let mut word_index = 0;
    let mut sorted = captions.to_vec();
    sorted.sort_by(|a, b| json_f32(a, "a").partial_cmp(&json_f32(b, "a")).unwrap());
    for caption in sorted {
        let tokens: Vec<String> = caption["text"]
            .as_str()
            .unwrap_or("")
            .split_whitespace()
            .map(normalize)
            .filter(|token| !token.is_empty())
            .collect();
        let mut last = None;
        for token in tokens {
            let end = (word_index + 8).min(words.len());
            let found = (word_index..end).find(|index| normalize(&words[*index].word) == token);
            match found {
                Some(index) => {
                    word_index = index + 1;
                    last = Some(index);
                }
                None => warnings.push(format!(
                    "cue \"{}\" word '{token}' not found near {:.2}s",
                    caption["text"].as_str().unwrap_or(""),
                    json_f32(&caption, "a").unwrap_or_default()
                )),
            }
        }
        if let Some(index) = last {
            let word_end = speech_end(index, &words, silence.as_deref());
            let cue_end = json_f32(&caption, "b").unwrap_or_default() as f64 - t0;
            if cue_end + options.tolerance < word_end {
                fails.entry("cue".into()).or_default().push(format!(
                    "{} \"{}\" ends {:.2}s, last word '{}' still sounds until {:.2}s",
                    (cue_end * FPS).round(),
                    caption["text"].as_str().unwrap_or(""),
                    cue_end,
                    words[index].word,
                    word_end
                ));
            }
        }
    }
    Ok(())
}

#[derive(Debug)]
struct Word {
    word: String,
    start: f64,
    end: f64,
}

impl Word {
    fn from_value(value: &Value) -> Option<Self> {
        Some(Self {
            word: value["word"].as_str()?.to_string(),
            start: value["start"].as_f64()?,
            end: value["end"].as_f64()?,
        })
    }
}

fn silence_windows(path: &Path, silence_db: f32) -> Result<Vec<bool>, String> {
    let output = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-i",
            &path.to_string_lossy(),
            "-ac",
            "1",
            "-ar",
            "16000",
            "-f",
            "f32le",
            "-",
        ])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let samples: Vec<f32> = output
        .stdout
        .chunks(4)
        .filter(|chunk| chunk.len() == 4)
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect();
    let mut levels = Vec::new();
    for chunk in samples.chunks(160).filter(|chunk| chunk.len() == 160) {
        let rms = (chunk.iter().map(|value| value * value).sum::<f32>() / 160.0).sqrt();
        levels.push(20.0 * (rms + 1e-9).log10());
    }
    let threshold = percentile(&levels, 95.0) + silence_db;
    Ok(levels.iter().map(|level| *level < threshold).collect())
}

fn speech_end(index: usize, words: &[Word], silence: Option<&[bool]>) -> f64 {
    let mut end = words[index].end;
    if index + 1 < words.len() && words[index + 1].start > words[index].start {
        end = end.min(words[index + 1].start);
    }
    let Some(silence) = silence else {
        return end;
    };
    let start = ((words[index].start + 0.08) * 100.0) as usize;
    let stop = (end * 100.0) as usize;
    for offset in start..stop.max(start) {
        let window = offset..(offset + 8).min(silence.len());
        if window.len() == 8 && silence[window].iter().all(|value| *value) {
            return offset as f64 / 100.0;
        }
    }
    end
}

fn percentile(values: &[f32], percentile: f32) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let position = (percentile / 100.0) * (sorted.len() - 1) as f32;
    let lower = position.floor() as usize;
    let upper = position.ceil() as usize;
    sorted[lower] + (sorted[upper] - sorted[lower]) * (position - lower as f32)
}

fn median(values: &[f32]) -> f32 {
    percentile(values, 50.0)
}

fn normalize(value: &str) -> String {
    value
        .to_lowercase()
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .collect()
}

fn words_path(options: &Options, cwd: &Path) -> Result<Option<PathBuf>, String> {
    if let Some(path) = &options.words {
        return Ok(Some(path.clone()));
    }
    let film = cwd.join("film.json");
    if film.is_file() {
        let value = read_json(&film)?;
        if let Some(path) = value["words"].as_str() {
            return Ok(Some(cwd.join(path)));
        }
    }
    let fallback = cwd.join("work/words_full.json");
    Ok(fallback.is_file().then_some(fallback))
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn find_root(start: &Path) -> Option<PathBuf> {
    let mut current = start.to_path_buf();
    loop {
        if current.join("tools").is_dir() && current.join("engine").is_dir() {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}

fn json_usize(value: &Value, key: &str) -> Option<usize> {
    value[key].as_u64().map(|value| value as usize)
}

fn json_f32(value: &Value, key: &str) -> Option<f32> {
    value[key].as_f64().map(|value| value as f32)
}

fn json_numbers(value: &Value) -> Vec<usize> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_u64())
        .map(|value| value as usize)
        .collect()
}

fn json_pairs(value: &Value) -> Vec<(usize, usize)> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let pair = item.as_array()?;
            Some((
                pair.first()?.as_u64()? as usize,
                pair.get(1)?.as_u64()? as usize,
            ))
        })
        .collect()
}

fn join_numbers(values: &[usize]) -> String {
    values
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn print_report(report: &Report) {
    println!(
        "frame_check ch{:02}: {} frames of {} (from {}), {} cues, cuts allowed {}{}, {} dissolves, kicks {}",
        report.chapter,
        report.frames,
        report.total,
        report.first,
        report.captions,
        if report.cuts.is_empty() { "none".into() } else { join_numbers(&report.cuts) },
        if report.cut_source.is_empty() { String::new() } else { format!(" [{}]", report.cut_source) },
        report.dissolves,
        if report.kicks.is_empty() { "none".into() } else { join_numbers(&report.kicks) }
    );
    println!(
        "  luma mean {:.3} min {:.3} max {:.3}; largest unallowed diff {:.3}",
        report.mean, report.min, report.max, report.largest_diff
    );
    for warning in report.warnings.iter().take(10) {
        println!("  WARN {warning}");
    }
    if report.fails.is_empty() {
        println!("frame_check ch{:02}: PASS", report.chapter);
    } else {
        for (kind, values) in &report.fails {
            println!(
                "  FAIL {kind}: {}{}",
                values
                    .iter()
                    .take(12)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("; "),
                if values.len() > 12 {
                    format!("; ... {} more", values.len() - 12)
                } else {
                    String::new()
                }
            );
        }
        println!("frame_check ch{:02}: FAIL", report.chapter);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        allowed_frames, allowed_kicks, frame_difference_bytes, median, normalize, percentile,
    };
    use serde_json::json;
    use std::{fs, process::Command};

    #[test]
    fn percentile_matches_gate_ordering() {
        assert_eq!(percentile(&[0.0, 1.0, 2.0, 3.0], 50.0), 1.5);
        assert_eq!(median(&[0.0, 1.0, 2.0]), 1.0);
    }

    #[test]
    fn normalizes_caption_words() {
        assert_eq!(normalize("Don't!"), "dont");
        assert_eq!(normalize("Äñ"), "");
    }

    #[test]
    fn reads_only_frames_from_kicks_blocks() {
        let root = std::env::temp_dir().join(format!("tatay-frame-check-{}", std::process::id()));
        let chapters = root.join("chapters");
        fs::create_dir_all(&chapters).expect("chapters directory");
        fs::write(
            chapters.join("ch01.js"),
            "const OTHER = { f: 99 }; const KICKS = [{ f: 12 }];",
        )
        .expect("chapter fixture");
        assert_eq!(
            allowed_kicks(&json!({}), &root, 1).expect("kick parse"),
            vec![12]
        );
        fs::remove_dir_all(root).expect("remove chapter fixture");
    }

    #[test]
    fn transition_windows_and_frame_differences_are_explicit() {
        let allowed = allowed_frames(&[10], &[20], &[(30, 31)]);
        assert!(allowed.contains(&10));
        assert!(allowed.contains(&11));
        assert!(allowed.contains(&19));
        assert!(allowed.contains(&23));
        assert!(allowed.contains(&30));
        assert!(allowed.contains(&32));
        assert_eq!(frame_difference_bytes(&[0, 255], &[255, 0]), 1.0);
    }

    #[test]
    fn decodes_a_synthetic_ffmpeg_fixture() {
        let root = std::env::temp_dir().join(format!("tatay-frame-video-{}", std::process::id()));
        fs::create_dir_all(&root).expect("video fixture directory");
        let video = root.join("black.mp4");
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=black:s=16x16:d=1:r=2",
                "-y",
            ])
            .arg(&video)
            .status()
            .expect("ffmpeg");
        assert!(status.success());
        let (means, diffs, skips) = super::decode_luma(&video).expect("decode fixture");
        assert_eq!(means.len(), 2);
        assert!(means.iter().all(|value| *value < 0.1));
        assert_eq!(diffs[1], 0.0);
        assert_eq!(skips[1], 0.0);
        fs::remove_dir_all(root).expect("remove video fixture");
    }
}
