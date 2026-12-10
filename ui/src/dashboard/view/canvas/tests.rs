use super::*;
use iced::widget::canvas::Program;

#[test]
fn tooltip_omits_zero_series_and_labels_delegated_counts() {
    for (counts, expected) in [
        (
            Counts {
                local: 2,
                remote: 3,
                serving: 4,
            },
            vec![("Local", 2), ("Delegated", 3), ("Serving", 4)],
        ),
        (
            Counts {
                local: 0,
                remote: 3,
                serving: 0,
            },
            vec![("Delegated", 3)],
        ),
        (
            Counts {
                local: 2,
                remote: 0,
                serving: 4,
            },
            vec![("Local", 2), ("Serving", 4)],
        ),
        (Counts::default(), vec![]),
    ] {
        assert_eq!(
            tooltip_rows(counts)
                .map(|(label, count, _)| (label, count))
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn hover_uses_the_sample_under_the_cursor_and_ignores_empty_space() {
    let mut bins = [None; crate::activity::SAMPLES];
    bins[0] = Some(Counts {
        local: 4,
        remote: 0,
        serving: 0,
    });
    bins[1] = Some(Counts {
        local: 0,
        remote: 1,
        serving: 1,
    });
    bins[2] = Some(Counts::default());
    bins[59] = Some(Counts {
        local: 1,
        remote: 0,
        serving: 0,
    });
    let chart = Chart(bins);
    // An offset bounds checks that window coordinates are translated correctly.
    let bounds = Rectangle::new(Point::new(100., 200.), Size::new(600., 96.));
    for (x, y, expected) in [
        (104., 204., Some(0)),
        (114., 278., Some(1)),
        (694., 285., Some(59)),
        (114., 220., None),  // Above the shorter bar.
        (109.5, 280., None), // Between bars.
        (124., 295., None),  // Zero-count baseline.
        (134., 285., None),  // Missing sample.
        (99., 280., None),
        (701., 280., None),
    ] {
        assert_eq!(
            chart.hovered(bounds, mouse::Cursor::Available(Point::new(x, y))),
            expected,
            "cursor ({x}, {y})"
        );
    }
    assert_eq!(chart.hovered(bounds, mouse::Cursor::Unavailable), None);
}

#[test]
fn changing_hover_requests_a_redraw_and_leaving_clears_it() {
    let mut bins = [None; crate::activity::SAMPLES];
    bins[0] = Some(Counts {
        local: 1,
        remote: 0,
        serving: 0,
    });
    let chart = Chart(bins);
    let bounds = Rectangle::with_size(Size::new(600., 96.));
    let position = Point::new(4., 90.);
    let event = iced::Event::Mouse(mouse::Event::CursorMoved { position });
    let cursor = mouse::Cursor::Available(position);
    let mut state = None;
    assert!(chart.update(&mut state, &event, bounds, cursor).is_some());
    assert_eq!(state, Some(0));
    assert!(chart.update(&mut state, &event, bounds, cursor).is_none());
    assert!(
        chart
            .update(
                &mut state,
                &iced::Event::Mouse(mouse::Event::CursorLeft),
                bounds,
                mouse::Cursor::Unavailable
            )
            .is_some()
    );
    assert_eq!(state, None);
}

#[test]
fn independent_series_peaks_are_not_added_as_simultaneous_jobs() {
    let mut bins = [None; crate::activity::SAMPLES];
    bins[59] = Some(Counts {
        local: 2,
        remote: 3,
        serving: 4,
    });
    assert_eq!(Chart(bins).peak(), 4.);
}
