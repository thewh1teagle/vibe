use std::sync::Arc;

use super::*;
use crate::encoder::{Encoder as Runner, EncoderOutput};
use crate::fbank::testdata::Npy;
use crate::fbank::{Fbank, Features};
use crate::tzf::tests::Writer;

const DIM: usize = 32;
const LANGUAGES: [&str; 3] = ["en", "uz-Latn", "uz-Cyrl"];
/// Shared pieces 0..4, then two pieces per language.
const PIECES: [&str; 10] = ["<blk>", "<sos/eos>", "<unk>", "ґ", "▁a", "b", "▁c", "d", "▁e", "f"];

fn settings() -> Vec<(String, i32)> {
    let mut list = vec![
        ("n_stacks", 2),
        ("pos_dim", 48),
        ("vocab", PIECES.len() as i32),
        ("decoder_dim", 8),
        ("joiner_dim", 8),
        ("context", 2),
        ("n_langs", 3),
        ("shared", 4),
        ("lang_size", 2),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect::<Vec<_>>();
    for stack in 0..2 {
        for (key, value) in [
            ("num_encoder_layers", 1),
            ("encoder_dim", DIM as i32),
            ("downsampling_factor", stack + 1),
            ("num_heads", 2),
            ("query_head_dim", 4),
            ("value_head_dim", 4),
            ("pos_head_dim", 4),
            ("cnn_module_kernel", 5),
        ] {
            list.push((format!("{key}.{stack}"), value));
        }
    }
    list
}

/// Names and shapes of a complete model: two stacks of one layer.
fn shapes() -> Vec<(String, Vec<usize>)> {
    let mut list: Vec<(String, Vec<usize>)> = Vec::new();
    let mut layer = |name: String, shape: &[usize]| {
        list.push((format!("{name}.weight"), shape.to_vec()));
        list.push((format!("{name}.bias"), vec![shape[0]]));
    };
    for (name, shape) in [
        ("conv.0", vec![8, 1, 3, 3]),
        ("conv.4", vec![32, 8, 3, 3]),
        ("conv.7", vec![128, 32, 3, 3]),
        ("convnext.depthwise_conv", vec![128, 1, 7, 7]),
        ("convnext.pointwise_conv1", vec![4, 128, 1, 1]),
        ("convnext.pointwise_conv2", vec![128, 4, 1, 1]),
        ("out", vec![DIM, 19 * 128]),
    ] {
        layer(format!("encoder_embed.{name}"), &shape);
    }
    for base in ["encoder.encoders.0.layers.0", "encoder.encoders.1.encoder.layers.0"] {
        layer(format!("{base}.self_attn_weights.in_proj"), &[24, DIM]);
        for (part, inner, mixed) in [
            ("self_attn1", 8, 8),
            ("self_attn2", 8, 8),
            ("nonlin_attention", 72, 24),
            ("conv_module1", 64, 32),
            ("conv_module2", 64, 32),
            ("feed_forward1", 6, 6),
            ("feed_forward2", 7, 7),
            ("feed_forward3", 8, 8),
        ] {
            layer(format!("{base}.{part}.in_proj"), &[inner, DIM]);
            layer(format!("{base}.{part}.out_proj"), &[DIM, mixed]);
        }
        for part in ["conv_module1", "conv_module2"] {
            layer(format!("{base}.{part}.depthwise_conv.causal_conv"), &[DIM, 1, 3]);
            layer(format!("{base}.{part}.depthwise_conv.chunkwise_conv"), &[DIM, 1, 5]);
        }
    }
    layer("joiner.encoder_proj".into(), &[8, DIM]);
    layer("joiner.decoder_proj".into(), &[8, 8]);
    layer("joiner.output_linear".into(), &[PIECES.len(), 8]);
    layer("joiner.duration_linear".into(), &[3, 8]);
    let mut plain = |name: String, shape: &[usize]| list.push((name, shape.to_vec()));
    plain("encoder_embed.out_norm.bias".into(), &[DIM]);
    plain("encoder_embed.out_norm.log_scale".into(), &[]);
    for base in ["encoder.encoders.0.layers.0", "encoder.encoders.1.encoder.layers.0"] {
        plain(format!("{base}.self_attn_weights.linear_pos.weight"), &[8, 48]);
        for part in ["conv_module1", "conv_module2"] {
            plain(format!("{base}.{part}.depthwise_conv.chunkwise_conv_scale"), &[2, DIM, 5]);
        }
        plain(format!("{base}.norm.bias"), &[DIM]);
        plain(format!("{base}.norm.log_scale"), &[]);
        plain(format!("{base}.bypass.bypass_scale"), &[DIM]);
        plain(format!("{base}.bypass_mid.bypass_scale"), &[DIM]);
    }
    plain("encoder.encoders.1.downsample.bias".into(), &[2]);
    plain("encoder.encoders.1.out_combiner.bypass_scale".into(), &[DIM]);
    plain("encoder.downsample_output.bias".into(), &[2]);
    plain("decoder.embedding.weight".into(), &[PIECES.len(), 8]);
    plain("decoder.conv.weight".into(), &[8, 4, 2]);
    plain("decoder.lstm.weight_ih_l0".into(), &[24, 8]);
    plain("decoder.lstm.weight_hh_l0".into(), &[24, 6]);
    plain("decoder.lstm.bias_ih_l0".into(), &[24]);
    plain("decoder.lstm.bias_hh_l0".into(), &[24]);
    plain("decoder.lstm_proj.weight".into(), &[8, 6]);
    plain("decoder.lstm_gate_m.g".into(), &[]);
    plain("lang_embed.weight".into(), &[3, DIM]);
    list
}

/// The same small model with a Zapformer: no sizes among the settings, a stack without
/// convolutions, and a second convolution in the decoder instead of the LSTM.
fn zapformer_settings() -> Vec<(String, i32)> {
    let mut list = settings();
    list.retain(|(key, _)| !["pos_dim", "vocab", "decoder_dim", "joiner_dim"].contains(&key.as_str()));
    for (key, value) in &mut list {
        match key.as_str() {
            "cnn_module_kernel.1" => *value = 0,
            "context" => *value = 3,
            _ => {}
        }
    }
    list.extend([("dec_conv2_k".to_owned(), 2), ("output_downsampling_factor".to_owned(), 2)]);
    list
}

fn zapformer_shapes() -> Vec<(String, Vec<usize>)> {
    let replaced = [
        "encoder.",
        "encoder_embed.out_norm",
        "encoder_embed.conv.",
        "decoder.lstm",
        "joiner.encoder_proj",
    ];
    let mut list = shapes();
    list.retain(|(name, _)| !replaced.iter().any(|prefix| name.starts_with(prefix)));
    let mut layer = |name: &str, shape: &[usize]| {
        list.push((format!("{name}.weight"), shape.to_vec()));
        list.push((format!("{name}.bias"), vec![shape[0]]));
    };
    layer("encoder_embed.conv.0", &[16, 1, 3, 3]);
    layer("encoder_embed.conv.3", &[64, 16, 3, 3]);
    layer("encoder_embed.conv.5", &[128, 64, 3, 3]);
    layer("decoder.conv2_in", &[8, 8]);
    layer("joiner.encoder_proj", &[8, 2 * DIM]);
    for (base, convolves) in [("encoder.encoders.0.layers.0", true), ("encoder.encoders.1.layers.0", false)] {
        layer(&format!("{base}.self_attn.qkp_in_proj"), &[24, DIM]);
        layer(&format!("{base}.self_attn.vg_in_proj"), &[24, DIM]);
        layer(&format!("{base}.self_attn.out_proj"), &[DIM, 8]);
        layer(&format!("{base}.feed_forward1.in_proj"), &[6, DIM]);
        layer(&format!("{base}.feed_forward1.out_proj"), &[DIM, 6]);
        if convolves {
            layer(&format!("{base}.feed_forward2.in_proj"), &[6, DIM]);
            layer(&format!("{base}.feed_forward2.out_proj"), &[DIM, 6]);
            layer(&format!("{base}.conv_module.in_proj"), &[2 * DIM, DIM]);
            layer(&format!("{base}.conv_module.out_proj"), &[DIM, DIM]);
        }
    }
    let mut plain = |name: &str, shape: &[usize]| list.push((name.to_owned(), shape.to_vec()));
    plain("encoder.encoders.0.layers.0.conv_module.depthwise_conv.weight", &[DIM, 1, 5]);
    plain("encoder.encoders.0.layers.0.conv_module.weighted_mean.weights", &[DIM]);
    for (stack, group) in [(0, DIM), (1, 2 * DIM)] {
        let base = format!("encoder.encoders.{stack}");
        plain(&format!("{base}.proj.weight"), &[DIM, group]);
        plain(&format!("{base}.input_scale"), &[1]);
        plain(&format!("{base}.residual_scales"), &[2]);
        plain(&format!("{base}.layers.0.self_attn.rel_pos.weight"), &[2, 4, 128]);
        plain(&format!("{base}.layers.0.self_attn.weighted_mean.weights"), &[8]);
        for name in ["self_attn.in_norm.scale", "self_attn.in_norm.eps"] {
            plain(&format!("{base}.layers.0.{name}"), &[1]);
        }
        for name in ["scale", "offset", "ballast_rms", "ballast_frames"] {
            plain(&format!("{base}.layers.0.norm.{name}"), &[1]);
        }
    }
    plain("encoder.out_norm.scale", &[1]);
    plain("encoder.out_norm.eps", &[1]);
    plain("decoder.conv2_dw.weight", &[8, 1, 2]);
    plain("decoder.conv2_dw.bias", &[8]);
    plain("decoder.conv2_out.weight", &[8, 4]);
    plain("decoder.conv2_gate.g", &[1]);
    list
}

const ZAPFORMER_TEXT: [(&str, &str); 1] = [("arch", "zapformer")];

type Description = (
    Vec<(String, i32)>,
    Vec<(String, Vec<usize>)>,
    &'static [(&'static str, &'static str)],
);

/// A complete model of each kind.
fn kinds() -> [Description; 2] {
    [
        (settings(), shapes(), &[]),
        (zapformer_settings(), zapformer_shapes(), &ZAPFORMER_TEXT),
    ]
}

fn model(settings: &[(String, i32)], shapes: &[(String, Vec<usize>)], texts: &[(&str, &str)]) -> Result<(Weights, Head)> {
    let mut writer = Writer(b"TZF7".to_vec());
    writer.u32(settings.len());
    for (key, value) in settings {
        writer.string(key);
        writer.0.extend(value.to_le_bytes());
    }
    writer.u32(LANGUAGES.len() + texts.len());
    for (index, code) in LANGUAGES.iter().enumerate() {
        writer.string(&format!("lang.{index}"));
        writer.string(code);
    }
    for (key, value) in texts {
        writer.string(key);
        writer.string(value);
    }
    writer.u32(shapes.len());
    let mut seed = 1u32;
    for (name, shape) in shapes {
        let values = (0..shape.iter().product::<usize>()).map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as f32 / 65536.0 * 0.2 - 0.1
        });
        writer.floats(name, shape, &values.collect::<Vec<_>>());
    }
    writer.u32(PIECES.len());
    PIECES.iter().for_each(|piece| writer.string(piece));
    build(Tzf::read(writer.0.as_slice(), false)?)
}

#[test]
fn a_complete_file_runs_from_features_to_tokens() {
    for (kind, width) in kinds().iter().zip([DIM, 2 * DIM]) {
        runs_from_features_to_tokens(kind, width);
    }
}

fn runs_from_features_to_tokens((settings, shapes, texts): &Description, width: usize) {
    let (weights, head) = model(settings, shapes, texts).unwrap();
    let samples = (0..16_000).map(|n| (n as f32 * 0.05).sin() * 0.1).collect::<Vec<_>>();
    let features = Fbank::new().compute(&samples);
    let mut encoder = Runner::new(Arc::new(weights), false).unwrap();
    let languages = &head.hybrid.languages;
    let output = encoder.forward(&features, Some(&languages[0].encoder)).unwrap();
    assert_eq!((output.frames, output.dim), (23, width));
    assert!(output.data.iter().all(|value| value.is_finite()));
    let other = encoder.forward(&features, Some(&languages[1].encoder)).unwrap();
    assert_ne!(output, other, "the language reaches the encoder");
    assert!(encoder.forward(&features, Some(&[0.0])).is_err());
    for token in head.decode(&languages[1], &output.data) {
        assert!(languages[1].pieces.contains(&token.id) && token.frame < output.frames);
    }
}

#[test]
fn every_missing_or_misshapen_tensor_is_an_error() {
    for (settings, complete, texts) in kinds() {
        check_every_tensor(&settings, &complete, texts);
    }
}

fn check_every_tensor(settings: &[(String, i32)], complete: &[(String, Vec<usize>)], texts: &[(&str, &str)]) {
    for index in 0..complete.len() {
        let name = &complete[index].0;
        let optional = ["decoder.lstm.weight_ih_l0", "joiner.duration_linear.weight"].contains(&name.as_str());
        let mut missing = complete.to_vec();
        missing.remove(index);
        assert!(optional || model(settings, &missing, texts).is_err(), "without {name}");

        let mut wrong = complete.to_vec();
        wrong[index].1.push(2);
        assert!(model(settings, &wrong, texts).is_err(), "{name} with another dimension");
        for axis in 0..complete[index].1.len() {
            // These may have any number of rows.
            if axis == 0 && ["lang_embed.weight"].contains(&name.as_str()) {
                continue;
            }
            let mut wrong = complete.to_vec();
            wrong[index].1[axis] += 1;
            assert!(model(settings, &wrong, texts).is_err(), "{name} wider along {axis}");
        }
    }
}

#[test]
fn rejects_settings_that_do_not_describe_the_model() {
    for (settings, shapes, texts) in kinds() {
        check_every_setting(&settings, &shapes, texts);
    }
    let other = model(&settings(), &shapes(), &[("arch", "conformer")]);
    assert!(matches!(other, Err(Error::UnsupportedArchitecture(name)) if name == "conformer"));
}

fn check_every_setting(settings: &[(String, i32)], shapes: &[(String, Vec<usize>)], texts: &[(&str, &str)]) {
    for index in 0..settings.len() {
        for value in [-1, 0, i32::MAX] {
            let mut changed = settings.to_vec();
            changed[index].1 = value;
            // Either part of the vocabulary may be empty.
            let may_be_none = ["shared", "lang_size"].contains(&changed[index].0.as_str());
            // So may a Zapformer stack's convolutions.
            let may_be_none = may_be_none || !texts.is_empty() && changed[index].0.starts_with("cnn_module_kernel");
            if value == 0 && may_be_none {
                continue;
            }
            assert!(model(&changed, shapes, texts).is_err(), "{} = {value}", changed[index].0);
        }
    }
}

#[test]
fn a_language_writes_its_own_block_and_the_common_ones() {
    let pieces = |settings: &[(String, i32)], texts: &[(&str, &str)]| {
        let (_, head) = model(settings, &shapes(), texts).unwrap();
        head.hybrid
            .languages
            .into_iter()
            .map(|language| language.pieces)
            .collect::<Vec<_>>()
    };
    let common = pieces(&settings(), &[]);
    assert_eq!(
        common,
        [
            vec![0, 1, 2, 3, 4, 5],
            vec![0, 1, 2, 3, 4, 5, 6, 7],
            vec![0, 1, 2, 3, 4, 5, 8, 9]
        ]
    );
    let mut separate = settings();
    separate.push(("first_block_all".into(), 0));
    let separate = pieces(&separate, &[("lang.2.own", "ґ")]);
    assert_eq!(separate, [vec![0, 1, 2, 4, 5], vec![0, 1, 2, 6, 7], vec![0, 1, 2, 3, 8, 9]]);
}

#[test]
fn picks_a_language_by_code_then_by_its_first_variant() {
    let (_, head) = model(&settings(), &shapes(), &[]).unwrap();
    let code = |wanted: &str| head.language(wanted).map(|language| language.code.clone());
    assert_eq!(code("en-US").unwrap(), "en");
    assert_eq!(code("UZ_cyrl").unwrap(), "uz-Cyrl");
    assert_eq!(code("uz").unwrap(), "uz-Latn");
    for unknown in ["de", "auto", ""] {
        assert!(matches!(code(unknown), Err(Error::UnsupportedLanguage(_))), "{unknown:?}");
    }
}

/// Compares every stage with dumps of TinyASR's own library:
/// `TINYASR_MODEL=<tzf> TINYASR_REF_DIR=<clips> TINYASR_LANGUAGE=ru cargo test -p
/// zipformer-rs --release matches_tinyasr -- --ignored --nocapture`. A clip is a directory of
/// `fbank`, `embed`, `stack<n>`, `encoder_out`, `tokens1` (greedy) and `tokens4` (beam).
///
/// TinyASR rounds activations to INT8 too, which alone moves its output by about 1.5%; dumps made
/// with `INT8_DOT=0` are plain f32, and on those the search has to agree token for token.
#[test]
#[ignore = "needs TINYASR_MODEL and TINYASR_REF_DIR"]
fn matches_tinyasr() {
    let variable = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
    let path = variable("TINYASR_MODEL");
    let mut clips = std::fs::read_dir(variable("TINYASR_REF_DIR"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    clips.sort();
    for use_gpu in [false, true] {
        let (weights, head) = open(Path::new(&path)).unwrap();
        let language = head.language(&variable("TINYASR_LANGUAGE")).unwrap();
        let mut encoder = Runner::new(Arc::new(weights), use_gpu).unwrap();
        let device = if encoder.on_gpu() { "gpu" } else { "cpu" };
        let (mut edits, mut total) = (0, 0);
        for clip in &clips {
            let npy = |name: &str| Npy::read(&clip.join(format!("{name}.npy")));
            let name = clip.file_name().unwrap().to_string_lossy();
            let fbank = npy("fbank");
            let features = Features {
                frames: fbank.shape[0],
                bins: fbank.shape[1],
                data: fbank.f32(),
            };
            let stages = encoder.forward_stages(&features, Some(&language.encoder)).unwrap();
            let relative = |stage: &str, got: &EncoderOutput| {
                let want = npy(stage).f32();
                assert_eq!(got.data.len(), want.len(), "{stage}");
                let error = got.data.iter().zip(&want).map(|(a, b)| ((a - b) as f64).powi(2)).sum::<f64>();
                let power = want.iter().map(|b| (*b as f64).powi(2)).sum::<f64>();
                (error / power).sqrt()
            };
            let embed = relative("embed", &stages.embed);
            let float_reference = embed < 1e-3 || !use_gpu && embed < 5e-3;
            let mut line = format!("{device} {name}: embed={embed:.1e}");
            for (index, stack) in stages.stacks.iter().enumerate() {
                line += &format!(" stack{index}={:.1e}", relative(&format!("stack{index}"), stack));
            }
            let error = relative("encoder_out", &stages.output);
            let exact = npy("encoder_out").f32();
            for (label, encoded) in [("same-encoder", &exact), ("own-encoder", &stages.output.data)] {
                for beam in [1, BEAM] {
                    let want = npy(&format!("tokens{beam}")).i32();
                    let want = want
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|&[id, frame]| (id, frame))
                        .collect::<Vec<_>>();
                    let got = decode(&head.hybrid, language, encoded, beam);
                    let got = got
                        .iter()
                        .map(|token| (token.id as i32, token.frame as i32))
                        .collect::<Vec<_>>();
                    let ids = |list: &[(i32, i32)]| list.iter().map(|token| token.0).collect::<Vec<_>>();
                    let distance = edit_distance(&ids(&got), &ids(&want));
                    let moved = got.iter().zip(&want).filter(|(a, b)| a != b).count();
                    line += &format!(" {label}/beam{beam}={distance}/{}", want.len());
                    if distance == 0 && moved > 0 {
                        line += &format!("({moved} moved)");
                    }
                    if label == "same-encoder" {
                        assert!(
                            got == want || !float_reference,
                            "{name}: the search differs on the same encoder output"
                        );
                    } else if beam == BEAM {
                        edits += distance;
                        total += want.len();
                    }
                }
            }
            println!("{line} output={error:.1e}");
            assert!(error < 0.1, "{name}: {error}");
        }
        println!("{device}: {edits} token edits in {total}");
    }
}

fn edit_distance(a: &[i32], b: &[i32]) -> usize {
    let mut row = (0..=b.len()).collect::<Vec<_>>();
    for (i, x) in a.iter().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let replaced = corner + usize::from(x != y);
            corner = row[j + 1];
            row[j + 1] = replaced.min(row[j] + 1).min(corner + 1);
        }
    }
    row[b.len()]
}
