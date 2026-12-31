//! Every size of RAM a model offers builds a machine that has it.

use runtime_commodore_amiga::{Accelerator, AmigaConfig, AmigaRuntimeKind, Model};

fn kickstart() -> Vec<u8> {
    let mut rom = vec![0u8; 256 * 1024];
    rom[..10].copy_from_slice(&[0, 8, 0, 0, 0, 0xF8, 0, 8, 0x60, 0xFE]);
    rom
}

/// The machine a configuration builds, or why it could not.
fn build(config: AmigaConfig) -> Result<AmigaRuntimeKind, String> {
    let rom = if config.model().is_a1000() {
        kickstart()[..64 * 1024].to_vec()
    } else {
        kickstart()
    };
    AmigaRuntimeKind::with_config(config, rom).map_err(|err| err.to_string())
}

#[test]
fn every_choice_builds() {
    for model in Model::VARIANTS {
        let choices = model.memory_choices();
        for &chip in choices.chip_kb {
            for &slow in choices.slow_kb {
                let is_a2000 = matches!(model, Model::A2000OcsPal | Model::A2000OcsNtsc);
                if is_a2000 && chip + slow > 1024 {
                    continue;
                }
                for &fast in [
                    choices.fast_kb[0],
                    choices.fast_kb[choices.fast_kb.len() - 1],
                ]
                .iter()
                {
                    let config = model
                        .config()
                        .with_memory(Some(chip), Some(slow), Some(fast))
                        .unwrap_or_else(|err| panic!("{model:?} {chip}/{slow}/{fast}: {err}"));
                    build(config)
                        .unwrap_or_else(|err| panic!("{model:?} {chip}/{slow}/{fast}: {err}"));
                }
            }
        }
    }
}

#[test]
fn a_models_own_memory_is_one_of_its_choices() {
    for model in Model::VARIANTS {
        let config = model.config();
        let (ram, choices) = (config.ram(), model.memory_choices());
        assert!(choices.chip_kb.contains(&ram.chip_kb), "{model:?}");
        assert!(choices.slow_kb.contains(&ram.slow_kb), "{model:?}");
        assert_eq!(config.with_memory(None, None, None), Ok(config));
    }
}

#[test]
fn a_size_the_model_cannot_hold_is_refused_with_what_it_takes() {
    let refuse = |model: Model, chip, slow, fast| {
        model
            .config()
            .with_memory(chip, slow, fast)
            .expect_err("refuses")
    };
    let text = refuse(Model::A500OcsPal, Some(1024), None, None);
    assert!(text.ends_with("takes chip RAM of 512K, not 1M"), "{text}");
    let text = refuse(Model::A1200AgaPal, None, Some(512), None);
    assert!(text.ends_with("takes no slow RAM, so not 512K"), "{text}");
    let text = refuse(Model::A1200AgaPal, None, None, Some(16384));
    assert!(text.ends_with("4M, 8M, not 16M"), "{text}");
    let text = refuse(Model::A500OcsPalGvpA530, None, None, Some(0));
    assert!(text.ends_with("1M, 2M, 4M, 8M, not 0"), "{text}");
    let text = refuse(Model::A2000OcsPal, None, Some(512), None);
    assert!(text.contains("1M on its board"), "{text}");
}

#[test]
fn an_a530s_fast_ram_is_on_the_accelerator() {
    let config = Model::A500OcsPalGvpA530
        .config()
        .with_memory(None, None, Some(8192))
        .expect("fits");
    assert_eq!(config.ram().fast_kb, 0);
    let Some(Accelerator::GvpA530(board)) = config.accelerator() else {
        panic!("the A530 stays fitted");
    };
    assert_eq!(board.ram_size().mib(), 8);
    build(config).expect("builds");
}

#[test]
fn an_a2000_takes_several_boards_in_order() {
    for model in [Model::A2000OcsPal, Model::A2000OcsNtsc] {
        for list in [
            &[2048, 512][..],
            &[512, 2048],
            &[4096, 4096],
            &[4096, 2048, 1024, 512, 512],
        ] {
            let config = model.config().with_fast_boards(list).expect("fits");
            assert_eq!(config.fast_boards_kb(), list);
            assert_eq!(config.ram().fast_kb, list.iter().sum::<u32>());
            build(config).unwrap_or_else(|err| panic!("{model:?} {list:?}: {err}"));
            // Other sizes can change without disturbing the boards.
            let config = config.with_memory(Some(512), Some(512), None);
            assert_eq!(config.expect("fits").fast_boards_kb(), list);
        }
    }
}

#[test]
fn one_size_means_the_same_in_a_list() {
    for model in Model::VARIANTS {
        for &size in model.memory_choices().fast_kb {
            assert_eq!(
                model.config().with_fast_boards(&[size]),
                model.config().with_memory(None, None, Some(size)),
            );
        }
    }
}

#[test]
fn a_list_the_model_cannot_hold_is_refused_with_the_reason() {
    let refuse =
        |model: Model, list: &[u32]| model.config().with_fast_boards(list).expect_err("refuses");
    for model in Model::VARIANTS {
        if !matches!(model, Model::A2000OcsPal | Model::A2000OcsNtsc) {
            let text = refuse(model, &[1024, 1024]);
            assert!(text.contains("only the A2000"), "{model:?}: {text}");
        }
    }
    let text = refuse(Model::A2000OcsPal, &[64; 6]);
    assert!(text.contains("5 Zorro II slots"), "{text}");
    let text = refuse(Model::A2000OcsPal, &[8192, 64]);
    assert!(text.contains("room for 8M"), "{text}");
    for size in [0, 192, 3072, u32::MAX] {
        let text = refuse(Model::A2000OcsPal, &[2048, size]);
        assert!(text.contains("takes fast RAM of 64K"), "{text}");
    }
}
