use super::*;
use crate::machine;

#[test]
fn panel_settings_write_each_given_setting_in_id_order_then_take_them_then_set_the_holder() {
    let all = PanelSettings {
        blade_offset: Some(BladeOffset::Mm0_275),
        media_weight: Some(1),
        vector_quality: Some(2),
        smoothing: Some(0),
        auto_unroll: Some(1),
        media_type: Some(4),
        force_g: Some(95),
        holder: Some(1),
    };
    assert_eq!(
        panel_settings(Series::JaguarV, &all).unwrap(),
        b"\x1b.C1;16;3:\x1b.C1;17;1:\x1b.C1;18;2:\x1b.C1;19;0:\x1b.C1;20;1:\x1b.C1;21;4:\x1b.C1;22;95:\x1b.C1;0:\x1b.C1;32;1:"
    );
}

#[test]
fn panel_settings_leave_out_what_is_not_given() {
    let force = PanelSettings { force_g: Some(80), ..PanelSettings::default() };
    assert_eq!(panel_settings(Series::RxII, &force).unwrap(), b"\x1b.C1;22;80:\x1b.C1;0:");
    let holder = PanelSettings { holder: Some(2), ..PanelSettings::default() };
    assert_eq!(panel_settings(Series::RxII, &holder).unwrap(), b"\x1b.C1;0:\x1b.C1;32;2:");
    let offset = PanelSettings { blade_offset: Some(BladeOffset::Mm1), ..PanelSettings::default() };
    assert_eq!(panel_settings(Series::ExpertII, &offset).unwrap(), b"\x1b.C1;16;7:\x1b.C1;0:");
}

#[test]
fn panel_settings_refuse_nothing_to_write_and_a_force_outside_the_series_range() {
    assert!(panel_settings(Series::JaguarV, &PanelSettings::default()).is_err());
    let force = |g| PanelSettings { force_g: Some(g), ..PanelSettings::default() };
    // 350 g is the Expert II's most, 700 g the Jaguar VI's.
    assert!(panel_settings(Series::ExpertII, &force(350)).is_ok());
    assert!(panel_settings(Series::ExpertII, &force(351)).is_err());
    assert!(panel_settings(Series::ExpertII, &force(5)).is_err());
    assert!(panel_settings(Series::JaguarVI, &force(700)).is_ok());
    assert!(panel_settings(Series::JaguarV, &force(700)).is_err());
}

#[test]
fn sensor_offset_adds_the_adjustment_and_half_a_micrometer_then_truncates_to_steps() {
    // x: (1.0 + 0.25 + 0.0005) × 40 = 50.02; y: (-0.5 + 0.0005) × 40 = -19.98, toward zero.
    assert_eq!(sensor_offset((1.0, -0.5), (0.25, 0.0)).unwrap(), b"\x1b.D6;50;-19:\x1b.C1;0:");
    // Half a micrometer short of a step still reaches it.
    assert_eq!(sensor_offset((0.0249996, 0.0), (0.0, 0.0)).unwrap(), b"\x1b.D6;1;0:\x1b.C1;0:");
}

#[test]
fn sensor_offset_refuses_values_that_are_not_finite_or_too_large() {
    assert!(sensor_offset((f64::NAN, 0.0), (0.0, 0.0)).is_err());
    assert!(sensor_offset((0.0, 0.0), (0.0, f64::INFINITY)).is_err());
    assert!(sensor_offset((60.0, 0.0), (40.5, 0.0)).is_err());
    assert!(sensor_offset((60.0, 0.0), (40.0, 0.0)).is_ok());
}

#[test]
fn queries_end_with_cr_lf() {
    assert_eq!(Query::Conditions.bytes(), b"\x1b.R1:\r\n");
    assert_eq!(Query::Model.bytes(), b"\x1b.R4:\r\n");
    assert_eq!(Query::Media.bytes(), b"OH;\r\n");
}

#[test]
fn fields_split_at_commas_and_crs_and_drop_semicolons() {
    assert_eq!(fields(b"a;,b\rc;\r\n").unwrap(), ["a", "b", "c", "\n"]);
    let long = [b'1'; 100];
    assert_eq!(fields(&long).unwrap(), [String::from_utf8(vec![b'1'; MAX_REPLY_LEN]).unwrap()]);
    assert!(fields(b"1,\xff,2").is_err());
}

#[test]
fn conditions_reply_gives_force_offset_quality_smoothing_and_unroll() {
    let c = parse_conditions(b"1,30,95,275,3,1,0,0\r\n").unwrap();
    assert_eq!(
        c,
        Conditions { force_g: 95, blade_offset_um: 275, blade_offset: Some(BladeOffset::Mm0_275), vector_quality: 3, smoothing: 1, auto_unroll: 0 }
    );
    // An offset the panel's list does not hold keeps its value.
    let odd = parse_conditions(b"1,30,95,260,3,1,0,0\r\n").unwrap();
    assert_eq!((odd.blade_offset_um, odd.blade_offset), (260, None));
}

#[test]
fn conditions_reply_refuses_too_few_fields_and_text_for_a_number() {
    assert!(parse_conditions(b"1,30,95,275,3,1,0").is_err());
    assert!(parse_conditions(b"1,30,heavy,275,3,1,0,0").is_err());
}

#[test]
fn model_reply_gives_the_trimmed_name_and_its_series() {
    let name = parse_model(b"0,1, Expert II 52 LX \r\n").unwrap();
    assert_eq!(name, "Expert II 52 LX");
    assert_eq!(Series::from_model_name(&name), Some(Series::ExpertII));
    assert_eq!(Series::from_model_name("Jaguar VI 61"), Some(Series::JaguarVI));
    assert_eq!(Series::from_model_name("Jaguar V 61 LX"), Some(Series::JaguarV));
    assert_eq!(Series::from_model_name("RX II 61"), Some(Series::RxII));
    assert_eq!(Series::from_model_name("Puma IV"), None);
    assert!(parse_model(b"0,1,  ,\r\n").is_err());
    assert!(parse_model(b"0,1,RX II 61").is_err());
}

#[test]
fn media_reply_gives_length_and_width_in_mm() {
    assert_eq!(parse_media(b"0,0,40000,24400\r\n").unwrap(), Media { length_mm: 1000.0, width_mm: 610.0 });
    assert!(parse_media(b"0,0,-40,24400\r\n").is_err());
    assert!(parse_media(b"0,0,40000\r").is_err());
}

#[test]
fn scale_and_holder_replies() {
    assert_eq!(parse_scale(b"0,500,498.5\r\n").unwrap(), Scale { x: 500.0, y: 498.5 });
    assert!(parse_scale(b"0,500,inf\r\n").is_err());
    assert_eq!(parse_holder(b"0,2\r\n").unwrap(), 2);
    assert!(parse_holder(b"0,300\r\n").is_err());
    assert!(parse_holder(b"0").is_err());
}

#[test]
fn usb_ids_are_gccs_vendor_and_its_two_product_ranges() {
    assert!(is_usb_cutter(0x0F0B, 0x8002));
    assert!(is_usb_cutter(0x0F0B, 0x815F));
    assert!(!is_usb_cutter(0x0F0B, 0x8001));
    assert!(!is_usb_cutter(0x0F0B, 0x8060));
    assert!(!is_usb_cutter(0x0B4D, 0x8002));
}

#[test]
fn machines_name_their_series() {
    let series = |id| Series::of(machine(id).unwrap());
    assert_eq!(series("gcc-jaguar-vi-61"), Some(Series::JaguarVI));
    assert_eq!(series("gcc-jaguar-v-61-lx"), Some(Series::JaguarV));
    assert_eq!(series("gcc-expert-ii-24"), Some(Series::ExpertII));
    assert_eq!(series("gcc-rx-ii-101s"), Some(Series::RxII));
    assert_eq!(series("silhouette-cameo-4"), None);
    assert_eq!(machine("gcc-rx-ii-101s").unwrap().default_language(), crate::Language::Hpgl);
}
