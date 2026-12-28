// Explicit feature-selected factory: each browser artifact links one family.
use super::*;
pub(super) fn create(
    family: &str,
    variant: &str,
    firmware: &FirmwareSet<'_>,
) -> Result<Box<dyn Host>, String> {
    match family {
        #[cfg(feature = "acorn-atom")]
        "acorn-atom" => build::<emu198x_runtime_acorn_atom::AtomRuntime>(variant, firmware),
        #[cfg(feature = "acorn-bbc-micro")]
        "acorn-bbc-micro" => {
            use emu198x_runtime_acorn_bbc_micro::BbcMicroRuntime as R;
            let model =
                R::model_from_id(variant).ok_or_else(|| format!("unknown variant: {variant}"))?;
            let runtime =
                R::from_firmware_with_basic(model, firmware).map_err(|e| e.to_string())?;
            Ok(Box::new(RuntimeHost {
                web: WebMachine::new(runtime),
            }))
        }
        #[cfg(feature = "acorn-electron")]
        "acorn-electron" => {
            build::<emu198x_runtime_acorn_electron::ElectronRuntime>(variant, firmware)
        }
        #[cfg(feature = "amstrad-cpc")]
        "amstrad-cpc" => build::<emu198x_runtime_amstrad_cpc::AmstradCpcRuntime>(variant, firmware),
        #[cfg(feature = "atari-2600")]
        "atari-2600" => build::<emu198x_runtime_atari_2600::Atari2600Runtime>(variant, firmware),
        #[cfg(feature = "atari-5200")]
        "atari-5200" => build::<emu198x_runtime_atari_5200::Atari5200Runtime>(variant, firmware),
        #[cfg(feature = "atari-7800")]
        "atari-7800" => build::<emu198x_runtime_atari_7800::Atari7800Runtime>(variant, firmware),
        #[cfg(feature = "atari-800xl")]
        "atari-800xl" => build::<emu198x_runtime_atari_800xl::Atari800xlRuntime>(variant, firmware),
        #[cfg(feature = "atari-st")]
        "atari-st" => build::<runtime_atari_st::AtariStRuntime>(variant, firmware),
        #[cfg(feature = "coleco-colecovision")]
        "coleco-colecovision" => {
            build::<emu198x_runtime_coleco_colecovision::CvRuntime>(variant, firmware)
        }
        #[cfg(feature = "commodore-amiga")]
        "commodore-amiga" => {
            build_by_frame::<runtime_commodore_amiga::AmigaRuntimeKind>(variant, firmware)
        }
        #[cfg(feature = "commodore-c64")]
        // With the C64's own queries: tape autoload waits on `tape.loaded`
        // and the screen text.
        "commodore-c64" => build_with_queries::<emu198x_runtime_commodore_c64::C64Runtime, _>(
            variant,
            firmware,
            emu198x_runtime_commodore_c64::C64SessionQueryProvider,
        ),
        #[cfg(feature = "commodore-c128")]
        // The family's queries too, for boot detection and the screen text.
        "commodore-c128" => build_with_queries::<emu198x_runtime_commodore_c64::C128Runtime, _>(
            variant,
            firmware,
            emu198x_runtime_commodore_c64::C64SessionQueryProvider,
        ),
        #[cfg(feature = "commodore-pet")]
        "commodore-pet" => build::<emu198x_runtime_commodore_pet::PetRuntime>(variant, firmware),
        #[cfg(feature = "commodore-vic-20")]
        "commodore-vic-20" => {
            build::<emu198x_runtime_commodore_vic_20::Vic20Runtime>(variant, firmware)
        }
        #[cfg(feature = "dragon")]
        "dragon" => build::<emu198x_runtime_dragon::DragonRuntime>(variant, firmware),
        #[cfg(feature = "jupiter-ace")]
        "jupiter-ace" => build::<emu198x_runtime_jupiter_ace::JupiterAceRuntime>(variant, firmware),
        #[cfg(feature = "mattel-aquarius")]
        "mattel-aquarius" => {
            build::<emu198x_runtime_mattel_aquarius::AquariusRuntime>(variant, firmware)
        }
        #[cfg(feature = "memotech-mtx")]
        "memotech-mtx" => build::<emu198x_runtime_memotech_mtx::MtxRuntime>(variant, firmware),
        #[cfg(feature = "msx")]
        "msx" => build_msx(false, variant, firmware),
        #[cfg(feature = "msx2")]
        // The MSX2 shares the MSX runtime; this family is its models only.
        "msx2" => build_msx(true, variant, firmware),
        #[cfg(feature = "nintendo-game-boy")]
        "nintendo-game-boy" => {
            build::<emu198x_runtime_nintendo_game_boy::GameBoyRuntime>(variant, firmware)
        }
        #[cfg(feature = "nintendo-nes")]
        "nintendo-nes" => build::<emu198x_runtime_nintendo_nes::NesRuntime>(variant, firmware),
        #[cfg(feature = "nintendo-snes")]
        "nintendo-snes" => {
            build_by_frame::<emu198x_runtime_nintendo_snes::SnesRuntime>(variant, firmware)
        }
        #[cfg(feature = "oric-atmos")]
        "oric-atmos" => build::<emu198x_runtime_oric_atmos::OricRuntime>(variant, firmware),
        #[cfg(feature = "sega-game-gear")]
        "sega-game-gear" => build::<emu198x_runtime_sega_game_gear::SmsRuntime>(variant, firmware),
        #[cfg(feature = "sega-mega-drive")]
        "sega-mega-drive" => build::<runtime_sega_mega_drive::MegaDriveRuntime>(variant, firmware),
        #[cfg(feature = "sega-master-system")]
        "sega-master-system" => {
            build::<emu198x_runtime_sega_master_system::SmsRuntime>(variant, firmware)
        }
        #[cfg(feature = "sega-sg-1000")]
        "sega-sg-1000" => build::<emu198x_runtime_sega_sg_1000::Sg1000Runtime>(variant, firmware),
        #[cfg(feature = "sinclair-zx-spectrum")]
        "sinclair-zx-spectrum" => {
            build_with_queries::<emu198x_runtime_sinclair_zx_spectrum::SpectrumRuntimeKind, _>(
                variant,
                firmware,
                emu198x_runtime_sinclair_zx_spectrum::SpectrumSessionQueryProvider,
            )
        }
        #[cfg(feature = "sinclair-zx80")]
        "sinclair-zx80" => build::<emu198x_runtime_sinclair_zx80::Zx80Runtime>(variant, firmware),
        #[cfg(feature = "sinclair-zx81")]
        "sinclair-zx81" => build::<emu198x_runtime_sinclair_zx81::Zx81Runtime>(variant, firmware),
        #[cfg(feature = "snk-neo-geo")]
        "snk-neo-geo" => build_with_queries::<runtime_snk_neo_geo::NeoGeoRuntime, _>(
            variant,
            firmware,
            runtime_snk_neo_geo::NeoGeoSessionQueryProvider,
        ),
        #[cfg(feature = "sord-m5")]
        "sord-m5" => build::<emu198x_runtime_sord_m5::M5Runtime>(variant, firmware),
        #[cfg(feature = "spectravideo-svi-328")]
        "spectravideo-svi-328" => {
            build::<emu198x_runtime_spectravideo_svi_328::Svi328Runtime>(variant, firmware)
        }
        #[cfg(feature = "tandy-coco")]
        "tandy-coco" => {
            use emu198x_runtime_tandy_coco::CocoRuntime as R;
            let model =
                R::model_from_id(variant).ok_or_else(|| format!("unknown variant: {variant}"))?;
            let runtime = R::from_firmware(model, firmware).map_err(|e| e.to_string())?;
            // The nominal cycle budget can stop the display mid-scanline.
            Ok(Box::new(RuntimeHost {
                web: WebMachine::new_with_frame_boundaries(runtime),
            }))
        }
        #[cfg(feature = "tatung-einstein")]
        "tatung-einstein" => {
            build::<emu198x_runtime_tatung_einstein::EinsteinRuntime>(variant, firmware)
        }
        _ => Err(format!("family is not compiled into this module: {family}")),
    }
}
pub(super) fn catalogue() -> Vec<Value> {
    let mut result = Vec::new();
    #[cfg(feature = "acorn-atom")]
    result.extend(profiles::<emu198x_runtime_acorn_atom::AtomRuntime>(
        "acorn-atom",
    ));
    #[cfg(feature = "acorn-bbc-micro")]
    result.extend(profiles::<emu198x_runtime_acorn_bbc_micro::BbcMicroRuntime>("acorn-bbc-micro"));
    #[cfg(feature = "acorn-electron")]
    result.extend(profiles::<emu198x_runtime_acorn_electron::ElectronRuntime>(
        "acorn-electron",
    ));
    #[cfg(feature = "amstrad-cpc")]
    result.extend(profiles::<emu198x_runtime_amstrad_cpc::AmstradCpcRuntime>(
        "amstrad-cpc",
    ));
    #[cfg(feature = "atari-2600")]
    result.extend(profiles::<emu198x_runtime_atari_2600::Atari2600Runtime>(
        "atari-2600",
    ));
    #[cfg(feature = "atari-5200")]
    result.extend(profiles::<emu198x_runtime_atari_5200::Atari5200Runtime>(
        "atari-5200",
    ));
    #[cfg(feature = "atari-7800")]
    result.extend(profiles::<emu198x_runtime_atari_7800::Atari7800Runtime>(
        "atari-7800",
    ));
    #[cfg(feature = "atari-800xl")]
    result.extend(profiles::<emu198x_runtime_atari_800xl::Atari800xlRuntime>(
        "atari-800xl",
    ));
    #[cfg(feature = "atari-st")]
    result.extend(profiles::<runtime_atari_st::AtariStRuntime>("atari-st"));
    #[cfg(feature = "coleco-colecovision")]
    result.extend(profiles::<emu198x_runtime_coleco_colecovision::CvRuntime>(
        "coleco-colecovision",
    ));
    #[cfg(feature = "commodore-amiga")]
    result.extend(profiles::<runtime_commodore_amiga::AmigaRuntimeKind>(
        "commodore-amiga",
    ));
    #[cfg(feature = "commodore-c64")]
    result.extend(profiles::<emu198x_runtime_commodore_c64::C64Runtime>(
        "commodore-c64",
    ));
    #[cfg(feature = "commodore-c128")]
    result.extend(profiles::<emu198x_runtime_commodore_c64::C128Runtime>(
        "commodore-c128",
    ));
    #[cfg(feature = "commodore-pet")]
    result.extend(profiles::<emu198x_runtime_commodore_pet::PetRuntime>(
        "commodore-pet",
    ));
    #[cfg(feature = "commodore-vic-20")]
    result.extend(profiles::<emu198x_runtime_commodore_vic_20::Vic20Runtime>(
        "commodore-vic-20",
    ));
    #[cfg(feature = "dragon")]
    result.extend(profiles::<emu198x_runtime_dragon::DragonRuntime>("dragon"));
    #[cfg(feature = "jupiter-ace")]
    result.extend(profiles::<emu198x_runtime_jupiter_ace::JupiterAceRuntime>(
        "jupiter-ace",
    ));
    #[cfg(feature = "mattel-aquarius")]
    result.extend(profiles::<emu198x_runtime_mattel_aquarius::AquariusRuntime>("mattel-aquarius"));
    #[cfg(feature = "memotech-mtx")]
    result.extend(profiles::<emu198x_runtime_memotech_mtx::MtxRuntime>(
        "memotech-mtx",
    ));
    #[cfg(feature = "msx")]
    result.extend(msx_profiles("msx", false));
    #[cfg(feature = "msx2")]
    result.extend(msx_profiles("msx2", true));
    #[cfg(feature = "nintendo-game-boy")]
    result
        .extend(profiles::<emu198x_runtime_nintendo_game_boy::GameBoyRuntime>("nintendo-game-boy"));
    #[cfg(feature = "nintendo-nes")]
    result.extend(profiles::<emu198x_runtime_nintendo_nes::NesRuntime>(
        "nintendo-nes",
    ));
    #[cfg(feature = "nintendo-snes")]
    result.extend(profiles::<emu198x_runtime_nintendo_snes::SnesRuntime>(
        "nintendo-snes",
    ));
    #[cfg(feature = "oric-atmos")]
    result.extend(profiles::<emu198x_runtime_oric_atmos::OricRuntime>(
        "oric-atmos",
    ));
    #[cfg(feature = "sega-game-gear")]
    result.extend(profiles::<emu198x_runtime_sega_game_gear::SmsRuntime>(
        "sega-game-gear",
    ));
    #[cfg(feature = "sega-mega-drive")]
    result.extend(profiles::<runtime_sega_mega_drive::MegaDriveRuntime>(
        "sega-mega-drive",
    ));
    #[cfg(feature = "sega-master-system")]
    result.extend(profiles::<emu198x_runtime_sega_master_system::SmsRuntime>(
        "sega-master-system",
    ));
    #[cfg(feature = "sega-sg-1000")]
    result.extend(profiles::<emu198x_runtime_sega_sg_1000::Sg1000Runtime>(
        "sega-sg-1000",
    ));
    #[cfg(feature = "sinclair-zx-spectrum")]
    result.extend(profiles::<
        emu198x_runtime_sinclair_zx_spectrum::SpectrumRuntimeKind,
    >("sinclair-zx-spectrum"));
    #[cfg(feature = "sinclair-zx80")]
    result.extend(profiles::<emu198x_runtime_sinclair_zx80::Zx80Runtime>(
        "sinclair-zx80",
    ));
    #[cfg(feature = "sinclair-zx81")]
    result.extend(profiles::<emu198x_runtime_sinclair_zx81::Zx81Runtime>(
        "sinclair-zx81",
    ));
    #[cfg(feature = "snk-neo-geo")]
    result.extend(profiles::<runtime_snk_neo_geo::NeoGeoRuntime>(
        "snk-neo-geo",
    ));
    #[cfg(feature = "sord-m5")]
    result.extend(profiles::<emu198x_runtime_sord_m5::M5Runtime>("sord-m5"));
    #[cfg(feature = "spectravideo-svi-328")]
    result.extend(profiles::<
        emu198x_runtime_spectravideo_svi_328::Svi328Runtime,
    >("spectravideo-svi-328"));
    #[cfg(feature = "tandy-coco")]
    result.extend(profiles::<emu198x_runtime_tandy_coco::CocoRuntime>(
        "tandy-coco",
    ));
    #[cfg(feature = "tatung-einstein")]
    result.extend(profiles::<emu198x_runtime_tatung_einstein::EinsteinRuntime>("tatung-einstein"));
    result
}

#[cfg(all(test, feature = "sord-m5"))]
mod sord_tests {
    #[test]
    fn separate_boards_keep_the_existing_family_and_profile_routes() {
        let entries: Vec<_> = super::catalogue()
            .into_iter()
            .filter(|v| v["family"] == "sord-m5")
            .collect();
        assert_eq!(entries.len(), 2);
        for id in ["sord-m5-ntsc", "sord-m5-pal"] {
            let entry = entries
                .iter()
                .find(|v| v["id"] == id)
                .expect("existing variant");
            assert_eq!(entry["profileId"], id);
            assert_eq!(entry["machineId"], id);
        }
    }
}

#[cfg(all(test, feature = "coleco-colecovision"))]
mod coleco_tests {
    #[test]
    fn separate_coleco_boards_keep_the_existing_family_and_profile_routes() {
        let entries: Vec<_> = super::catalogue()
            .into_iter()
            .filter(|v| v["family"] == "coleco-colecovision")
            .collect();
        assert_eq!(entries.len(), 2);
        for id in ["coleco-colecovision-ntsc", "coleco-colecovision-pal"] {
            let entry = entries
                .iter()
                .find(|v| v["id"] == id)
                .expect("existing variant");
            assert_eq!(entry["profileId"], id);
            assert_eq!(entry["machineId"], id);
        }
    }
}

#[cfg(all(test, feature = "spectravideo-svi-328"))]
mod svi_tests {
    #[test]
    fn separate_svi_boards_keep_the_existing_family_and_profile_routes() {
        let entries: Vec<_> = super::catalogue()
            .into_iter()
            .filter(|v| v["family"] == "spectravideo-svi-328")
            .collect();
        assert_eq!(entries.len(), 2);
        for id in ["spectravideo-svi-328-ntsc", "spectravideo-svi-328-pal"] {
            let entry = entries
                .iter()
                .find(|v| v["id"] == id)
                .expect("existing variant");
            assert_eq!(entry["profileId"], id);
            assert_eq!(entry["machineId"], id);
        }
    }
}
