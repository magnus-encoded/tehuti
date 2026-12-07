#[cfg(test)]
mod width_cycle {
    use core::ops::{Add as _, Div as _, Sub as _};
    use tehuti_core::layout::{
        Command, Layout, LayoutConfig, OutputGeometry, OutputId, PresetSize, Rect, SizeChange, WindowId,
        WindowRules,
    };

    fn layout(initial: Option<PresetSize>) -> Layout {
        layout_with_presets(
            initial,
            vec![
                PresetSize::Proportion(1.0_f64.div(3.0)),
                PresetSize::Fixed(581.0),
                PresetSize::Proportion(2.0_f64.div(3.0)),
                PresetSize::Proportion(1.0),
            ],
        )
    }

    fn layout_with_presets(initial: Option<PresetSize>, presets: Vec<PresetSize>) -> Layout {
        let mut layout = Layout::try_new(LayoutConfig {
            gaps: 10.0,
            border: 2.0,
            default_column_width: initial,
            preset_column_widths: presets,
            ..LayoutConfig::default()
        })
        .unwrap();
        let area = Rect {
            x: 0.0,
            y: 0.0,
            width: 1200.0,
            height: 600.0,
        };
        layout
            .add_output(OutputId(0), OutputGeometry { area, usable: area }, None)
            .unwrap();
        layout.add_window(WindowId(0), WindowRules::default()).unwrap();
        layout
    }

    fn assert_cycle(layout: &mut Layout, command: Command, expected: &[f64]) {
        for width in expected {
            layout.apply(command);
            let snapshot = layout.snapshot();
            let actual = snapshot.outputs[0].workspaces[0].columns[0].tiles[0].tile.width;
            assert!(actual.sub(width).abs() < 0.000_001, "{actual} != {width}");
        }
    }

    #[test]
    fn cycling_the_right_column_fits_before_a_focus_round_trip() {
        for command in [
            Command::SwitchPresetColumnWidth,
            Command::SwitchPresetColumnWidthBack,
        ] {
            let mut layout = Layout::new(LayoutConfig::default());
            let area = Rect {
                x: 0.0,
                y: 0.0,
                width: 2560.0,
                height: 1440.0,
            };
            layout
                .add_output(OutputId(0), OutputGeometry { area, usable: area }, None)
                .unwrap();
            layout.add_window(WindowId(0), WindowRules::default()).unwrap();
            layout.apply(Command::SetColumnWidth(SizeChange::SetProportion(0.5)));
            layout.add_window(WindowId(1), WindowRules::default()).unwrap();
            for _ in 0..3 {
                layout.apply(command);
                let snapshot = layout.snapshot();
                assert_eq!(snapshot.focused_window, Some(WindowId(1)));
                let direct = snapshot.outputs[0].workspaces[0].columns[1].tiles[0].tile;
                layout.apply(Command::FocusColumnLeft);
                layout.apply(Command::FocusColumnRight);
                let returned = layout.snapshot().outputs[0].workspaces[0].columns[1].tiles[0].tile;
                assert!(
                    direct.x >= 0.0 && direct.x.add(direct.width) <= 2560.0,
                    "{direct:?}"
                );
                assert_eq!(direct, returned);
                assert_eq!(layout.snapshot().focused_window, Some(WindowId(1)));
            }
        }
    }

    #[test]
    fn width_cycle_advances_from_a_client_minimum_width() {
        let mut layout = layout(None);
        // The client commits its minimum width instead of a smaller requested size.
        layout.report_client_width(WindowId(0), 646.0).unwrap();
        assert_cycle(
            &mut layout,
            Command::SwitchPresetColumnWidth,
            &[783.333_333_333_333_3, 1180.0, 386.666_666_666_666_63, 585.0],
        );
    }

    #[test]
    fn width_cycle_goes_back_from_a_client_minimum_width() {
        let mut layout = layout(None);
        layout.report_client_width(WindowId(0), 646.0).unwrap();
        assert_cycle(
            &mut layout,
            Command::SwitchPresetColumnWidthBack,
            &[585.0, 386.666_666_666_666_63, 1180.0, 783.333_333_333_333_3],
        );
    }

    #[test]
    fn width_cycle_advances_after_another_resize_action() {
        let mut layout = layout(Some(PresetSize::Proportion(1.0_f64.div(3.0))));
        layout.apply(Command::SetColumnWidth(SizeChange::SetFixed(646.0)));
        assert_cycle(
            &mut layout,
            Command::SwitchPresetColumnWidth,
            &[783.333_333_333_333_3],
        );
        layout.apply(Command::SetColumnWidth(SizeChange::SetProportion(0.55)));
        assert_cycle(&mut layout, Command::SwitchPresetColumnWidthBack, &[585.0]);
    }

    #[test]
    fn width_cycle_leaves_full_width_in_both_directions() {
        let mut layout = layout(None);
        layout.apply(Command::MaximizeColumn);
        assert_cycle(
            &mut layout,
            Command::SwitchPresetColumnWidth,
            &[386.666_666_666_666_63, 585.0],
        );
        layout.apply(Command::MaximizeColumn);
        assert_cycle(
            &mut layout,
            Command::SwitchPresetColumnWidthBack,
            &[783.333_333_333_333_3, 585.0],
        );
    }

    #[test]
    fn width_cycle_compares_fixed_and_proportional_sizes_in_pixels() {
        let mut layout = layout(Some(PresetSize::Proportion(0.5)));
        assert_cycle(
            &mut layout,
            Command::SwitchPresetColumnWidth,
            &[783.333_333_333_333_3],
        );
        layout.apply(Command::SetColumnWidth(SizeChange::SetProportion(0.5)));
        assert_cycle(
            &mut layout,
            Command::SwitchPresetColumnWidthBack,
            &[386.666_666_666_666_63],
        );
    }

    #[test]
    fn width_cycle_advances_from_a_drifted_proportion() {
        let mut layout = layout(Some(PresetSize::Proportion(0.500_000_000_1)));
        assert_cycle(
            &mut layout,
            Command::SwitchPresetColumnWidth,
            &[783.333_333_333_333_3],
        );
    }

    #[test]
    fn width_cycle_uses_size_order_and_wraps_without_a_full_width_preset() {
        let mut layout = layout_with_presets(
            Some(PresetSize::Proportion(1.0)),
            vec![
                PresetSize::Fixed(781.0),
                PresetSize::Fixed(381.0),
                PresetSize::Fixed(581.0),
            ],
        );
        assert_cycle(
            &mut layout,
            Command::SwitchPresetColumnWidth,
            &[385.0, 585.0, 785.0, 385.0],
        );
        assert_cycle(
            &mut layout,
            Command::SwitchPresetColumnWidthBack,
            &[785.0, 585.0, 385.0, 785.0],
        );
    }

    #[test]
    fn width_cycle_without_presets_preserves_the_current_width() {
        let mut layout = layout_with_presets(Some(PresetSize::Fixed(646.0)), vec![]);
        assert_cycle(&mut layout, Command::SwitchPresetColumnWidth, &[650.0, 650.0]);
        assert_cycle(&mut layout, Command::SwitchPresetColumnWidthBack, &[650.0, 650.0]);
    }
}
