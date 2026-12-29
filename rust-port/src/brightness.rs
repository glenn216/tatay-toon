use std::process::Command;

const SAMPLE_EVERY: usize = 15;
const LOW: f64 = 0.45;
const HIGH: f64 = 0.75;

pub fn run(path: &str) -> i32 {
    match check(path) {
        Ok(samples) if samples.is_empty() => {
            println!("brightness: no samples");
            2
        }
        Ok(samples) => {
            let mean = samples.iter().sum::<f64>() / samples.len() as f64;
            let min = samples.iter().copied().fold(f64::INFINITY, f64::min);
            let max = samples.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let low: Vec<_> = samples
                .iter()
                .enumerate()
                .filter_map(|(index, value)| (*value < LOW).then_some(index * SAMPLE_EVERY))
                .collect();
            let high: Vec<_> = samples
                .iter()
                .enumerate()
                .filter_map(|(index, value)| (*value > HIGH).then_some(index * SAMPLE_EVERY))
                .collect();
            print!(
                "brightness mean {mean:.3}  min {min:.3}  max {max:.3}  ({} samples)",
                samples.len()
            );
            if !low.is_empty() {
                print!("  TOO DARK at frames {}", frames(&low));
            }
            if !high.is_empty() {
                print!("  TOO BRIGHT at frames {}", frames(&high));
            }
            println!();
            if low.is_empty() && high.is_empty() {
                0
            } else {
                1
            }
        }
        Err(error) => {
            eprintln!("brightness: {error}");
            2
        }
    }
}

fn check(path: &str) -> Result<Vec<f64>, String> {
    let output = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-i",
            path,
            "-vf",
            "select='not(mod(n,15))',signalstats,metadata=print:key=lavfi.signalstats.YAVG:file=-",
            "-f",
            "null",
            "-",
        ])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(parse_samples(&String::from_utf8_lossy(&output.stdout)))
}

fn parse_samples(text: &str) -> Vec<f64> {
    text.lines()
        .filter_map(|line| line.strip_prefix("lavfi.signalstats.YAVG="))
        .filter_map(|value| value.parse::<f64>().ok())
        .map(|value| value / 255.0)
        .collect()
}

fn frames(values: &[usize]) -> String {
    values
        .iter()
        .take(12)
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::{frames, parse_samples, HIGH, LOW};

    #[test]
    fn uses_the_python_gate_thresholds() {
        assert_eq!(LOW, 0.45);
        assert_eq!(HIGH, 0.75);
    }

    #[test]
    fn limits_reported_frames_to_twelve() {
        let values: Vec<_> = (0..20).collect();
        assert_eq!(frames(&values), "0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11");
    }

    #[test]
    fn parses_ffmpeg_signalstats_output() {
        let output = "frame:0 pts:0\nlavfi.signalstats.YAVG=127.5\nother=value\nlavfi.signalstats.YAVG=255\n";
        assert_eq!(parse_samples(output), vec![0.5, 1.0]);
    }
}
