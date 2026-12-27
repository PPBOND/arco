//! Where the conversations of a split window stand: in columns of one or two.

/// As many as can still be followed.
pub(super) const MOST: usize = 4;
const STACK: usize = 2;
/// Between two panes, where the chrome shows.
pub(crate) const GAP: f32 = 8.;
/// No pane gets smaller. Those that do not fit leave the screen until there is room again.
pub(crate) const LEAST: (f32, f32) = (340., 260.);
/// A second column needs this much for each. Any further one has to leave them more, or else four
/// conversations would stand in narrow strips where two by two is easier to read.
const ROOMY: (f32, f32) = (360., 320.);
const WIDE: f32 = 440.;

#[derive(Default)]
pub(crate) struct Grid {
    columns: Vec<Column>,
    /// The room for all of them, as last drawn.
    size: (f32, f32),
    hidden: Vec<u64>,
}

/// Shares count against each other. They need no particular sum.
struct Column {
    share: f32,
    cells: Vec<Cell>,
}

struct Cell {
    pane: u64,
    share: f32,
}

/// What a window shows of a grid, in logical pixels.
#[derive(Debug, PartialEq)]
pub(super) struct Plan {
    pub columns: Vec<PlannedColumn>,
}

#[derive(Debug, PartialEq)]
pub(super) struct PlannedColumn {
    at: usize,
    pub width: f32,
    pub cells: Vec<PlannedCell>,
}

#[derive(Debug, PartialEq)]
pub(super) struct PlannedCell {
    at: usize,
    pub pane: u64,
    pub height: f32,
}

impl Grid {
    pub(super) fn is_empty(&self) -> bool {
        self.columns.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.columns.clear();
        self.hidden.clear();
    }

    pub(super) fn begin(&mut self, pane: u64) {
        self.columns = vec![Column {
            share: 1.,
            cells: vec![Cell { pane, share: 1. }],
        }];
    }

    pub(crate) fn set_size(&mut self, size: (f32, f32)) {
        self.size = size;
    }

    pub(super) fn hidden(&self, pane: u64) -> bool {
        self.hidden.contains(&pane)
    }

    /// The panes, column by column.
    pub(super) fn panes(&self) -> impl Iterator<Item = u64> {
        let cells = self.columns.iter().flat_map(|column| &column.cells);
        cells.map(|cell| cell.pane)
    }

    fn column_of(&self, pane: u64) -> Option<usize> {
        let has = |column: &Column| column.cells.iter().any(|cell| cell.pane == pane);
        self.columns.iter().position(has)
    }

    pub(super) fn full(&self) -> bool {
        self.panes().count() >= MOST
    }

    /// Makes room beside a pane: to the right as long as it is roomy there, else below, and only
    /// then in less room. The error says whether there are as many as can be.
    pub(super) fn add(&mut self, beside: u64, pane: u64) -> Result<(), bool> {
        if self.full() {
            return Err(true);
        }
        let at = self.column_of(beside).unwrap_or(0);
        let columns = self.columns.len();
        let (width, height) = self.size;
        // Before the first frame nobody knows how much room there is.
        let unknown = width <= 0.;
        let right = |least: f32| unknown || (width + GAP) / (columns + 1) as f32 - GAP >= least;
        let below = |least: f32| (height - GAP) * 0.5 >= least;
        let low = (0..columns).filter(|column| self.columns[*column].cells.len() < STACK);
        let low = low.min_by_key(|column| column.abs_diff(at));
        let stack = match low {
            _ if right(if columns == 1 { ROOMY.0 } else { WIDE }) => None,
            Some(column) if below(ROOMY.1) => Some(column),
            _ if right(LEAST.0) => None,
            Some(column) if below(LEAST.1) => Some(column),
            _ => return Err(false),
        };
        if let Some(column) = stack {
            let cells = &mut self.columns[column].cells;
            let share = cells.iter().map(|cell| cell.share).sum::<f32>() / cells.len() as f32;
            let after = cells.iter().position(|cell| cell.pane == beside);
            let after = after.map_or(cells.len(), |cell| cell + 1);
            cells.insert(after, Cell { pane, share });
        } else {
            let share = self.columns.iter().map(|column| column.share).sum::<f32>();
            let share = share / columns as f32;
            let cells = vec![Cell { pane, share: 1. }];
            self.columns.insert(at + 1, Column { share, cells });
        }
        Ok(())
    }

    /// Takes a pane out and names the one nearest to it.
    pub(super) fn remove(&mut self, pane: u64) -> u64 {
        let Some(at) = self.column_of(pane) else {
            return self.panes().next().unwrap_or(pane);
        };
        self.hidden.retain(|hidden| *hidden != pane);
        let column = &mut self.columns[at];
        column.cells.retain(|cell| cell.pane != pane);
        if let Some(cell) = column.cells.first() {
            return cell.pane;
        }
        self.columns.remove(at);
        let near = at.saturating_sub(1);
        self.columns
            .get(near)
            .and_then(|column| column.cells.first())
            .map_or(pane, |cell| cell.pane)
    }

    /// The least width in which every column shows.
    pub(super) fn least_width(&self, gap: f32) -> f32 {
        span(self.columns.len().max(1), LEAST.0, gap)
    }

    /// Lays the panes out. The one with the focus always shows.
    pub(super) fn plan(&mut self, size: (f32, f32), gap: f32, scale: f32, focused: u64) -> Plan {
        self.size = size;
        let keep = self.column_of(focused).unwrap_or(0);
        let shares: Vec<f32> = self.columns.iter().map(|column| column.share).collect();
        let columns = fit(&shares, size.0, LEAST.0, (gap, scale), keep);
        let columns = columns.into_iter().map(|(at, width)| {
            let cells = &self.columns[at].cells;
            let keep = cells.iter().position(|cell| cell.pane == focused);
            let shares: Vec<f32> = cells.iter().map(|cell| cell.share).collect();
            let rows = fit(&shares, size.1, LEAST.1, (gap, scale), keep.unwrap_or(0));
            let cells = rows.into_iter().map(|(row, height)| PlannedCell {
                at: row,
                pane: cells[row].pane,
                height,
            });
            PlannedColumn {
                at,
                width,
                cells: cells.collect(),
            }
        });
        let plan = Plan {
            columns: columns.collect(),
        };
        let shown = |pane| {
            let mut columns = plan.columns.iter();
            columns.any(|column| column.cells.iter().any(|cell| cell.pane == pane))
        };
        self.hidden = self.panes().filter(|pane| !shown(*pane)).collect();
        plan
    }

    /// Moves the edge between a column and the next one. No other edge moves.
    pub(super) fn widen(&mut self, plan: &Plan, column: usize, width: f32) {
        let shown = plan.columns.iter().map(|column| (column.at, column.width));
        let sizes = moved(shown, column, width);
        let mut parts: Vec<_> = self
            .columns
            .iter_mut()
            .map(|part| &mut part.share)
            .collect();
        reshare(&mut parts, &sizes);
    }

    /// Moves the edge below a pane.
    pub(super) fn heighten(&mut self, plan: &Plan, column: usize, height: f32) {
        let planned = &plan.columns[column];
        let shown = planned.cells.iter().map(|cell| (cell.at, cell.height));
        let sizes = moved(shown, 0, height);
        let cells = &mut self.columns[planned.at].cells;
        let mut parts: Vec<_> = cells.iter_mut().map(|part| &mut part.share).collect();
        reshare(&mut parts, &sizes);
    }

    pub(super) fn even(&mut self) {
        for column in &mut self.columns {
            column.share = 1.;
            column.cells.iter_mut().for_each(|cell| cell.share = 1.);
        }
    }

    /// The shares as they stand, for the next start.
    pub(super) fn shares(&self) -> impl Iterator<Item = (f32, impl Iterator<Item = (u64, f32)>)> {
        self.columns.iter().map(|column| {
            let cells = column.cells.iter().map(|cell| (cell.pane, cell.share));
            (column.share, cells)
        })
    }

    pub(super) fn with_shares(&mut self, columns: Vec<(f32, Vec<(u64, f32)>)>) {
        let columns = columns.into_iter().map(|(share, cells)| Column {
            share,
            cells: cells
                .into_iter()
                .map(|(pane, share)| Cell { pane, share })
                .collect(),
        });
        self.columns = columns.collect();
    }
}

fn span(count: usize, least: f32, gap: f32) -> f32 {
    count as f32 * least + (count - 1) as f32 * gap
}

/// The sizes of the parts that fit in `room`, `gap` apart and on whole pixels. `keep` always fits.
/// A part whose share is too small gets the least, and the others divide the rest.
fn fit(
    shares: &[f32],
    room: f32,
    least: f32,
    (gap, scale): (f32, f32),
    keep: usize,
) -> Vec<(usize, f32)> {
    let mut parts: Vec<usize> = (0..shares.len()).collect();
    while parts.len() > 1 && span(parts.len(), least, gap) > room {
        let last = parts.iter().rposition(|part| *part != keep);
        parts.remove(last.unwrap_or(0));
    }
    let room = (room - gap * parts.len().saturating_sub(1) as f32).max(0.);
    let least = least.min(room / parts.len().max(1) as f32);
    let mut small: Vec<usize> = Vec::new();
    let sized = loop {
        let wide = parts.iter().filter(|part| !small.contains(part));
        let sum: f32 = wide.clone().map(|part| shares[*part].max(0.01)).sum();
        let rest = room - least * small.len() as f32;
        let size = |part: usize| shares[part].max(0.01) / sum * rest;
        let more: Vec<usize> = wide.copied().filter(|p| size(*p) < least - 0.01).collect();
        if more.is_empty() {
            let size = |part: &usize| {
                let small = small.contains(part);
                if small { least } else { size(*part) }
            };
            break parts.iter().map(size).collect::<Vec<f32>>();
        }
        small.extend(more);
    };
    // Each edge goes to the nearest pixel, so that the parts still fill the room.
    let whole = |edge: f32| (edge * scale).round() / scale;
    let mut end = 0.;
    let parts = parts.into_iter().zip(sized).map(|(part, size)| {
        let start = whole(end);
        end += size;
        (part, whole(end) - start)
    });
    parts.collect()
}

/// The sizes after the edge behind `part` moved so that it is `size` large.
fn moved(shown: impl Iterator<Item = (usize, f32)>, part: usize, size: f32) -> Vec<(usize, f32)> {
    let mut sizes: Vec<(usize, f32)> = shown.collect();
    if part + 1 < sizes.len() {
        let both = sizes[part].1 + sizes[part + 1].1;
        sizes[part].1 = size;
        sizes[part + 1].1 = both - size;
    }
    sizes
}

/// Makes the shares follow the sizes on the screen. What is hidden keeps its share of the whole.
fn reshare(shares: &mut [&mut f32], sizes: &[(usize, f32)]) {
    let before: f32 = sizes.iter().map(|(at, _)| *shares[*at]).sum();
    let now: f32 = sizes.iter().map(|(_, size)| size).sum();
    if before <= 0. || now <= 0. {
        return;
    }
    for (at, share) in shares.iter_mut().enumerate() {
        let size = sizes.iter().find(|(shown, _)| *shown == at);
        **share = size.map_or(**share * now / before, |(_, size)| *size);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(columns: &[&[u64]]) -> Grid {
        let mut grid = Grid::default();
        let columns = columns.iter();
        let columns = columns.map(|cells| (1., cells.iter().map(|pane| (*pane, 1.)).collect()));
        grid.with_shares(columns.collect());
        grid
    }

    fn placed(plan: &Plan) -> Vec<(f32, Vec<(u64, f32)>)> {
        let columns = plan.columns.iter().map(|column| {
            let cells = column.cells.iter().map(|cell| (cell.pane, cell.height));
            (column.width, cells.collect())
        });
        columns.collect()
    }

    #[test]
    fn a_new_pane_goes_right_while_it_is_roomy_there_and_below_after_that() {
        let mut wide = grid(&[&[0]]);
        wide.set_size((1420., 700.));
        for pane in 1..=3 {
            wide.add(pane - 1, pane).unwrap();
        }
        // Three columns are wide enough. The fourth pane goes below the one with the focus.
        assert_eq!(
            placed(&wide.plan((1420., 700.), GAP, 1., 0)),
            [
                (468., vec![(0, 700.)]),
                (468., vec![(1, 700.)]),
                (468., vec![(2, 346.), (3, 346.)]),
            ]
        );
        assert_eq!(wide.add(0, 4), Err(true));
        let mut square = grid(&[&[0]]);
        square.set_size((1000., 700.));
        for pane in 1..=3 {
            square.add(pane - 1, pane).unwrap();
        }
        assert_eq!(
            placed(&square.plan((1000., 700.), GAP, 1., 0)),
            [
                (496., vec![(0, 346.), (3, 346.)]),
                (496., vec![(1, 346.), (2, 346.)]),
            ]
        );
    }

    #[test]
    fn a_small_window_takes_a_pane_only_where_it_can_be_read() {
        for (size, column) in [
            ((800., 700.), Some(1)),
            // Below is roomier than two narrow columns.
            ((700., 700.), Some(0)),
            ((700., 500.), Some(1)),
            ((600., 540.), Some(0)),
            ((600., 500.), None),
        ] {
            let mut grid = grid(&[&[0]]);
            grid.set_size(size);
            let added = grid.add(0, 1);
            assert_eq!(added.is_ok(), column.is_some(), "{size:?}");
            assert_eq!(grid.column_of(1), column, "{size:?}");
        }
    }

    #[test]
    fn what_does_not_fit_leaves_and_comes_back_and_the_focus_never_leaves() {
        let mut grid = grid(&[&[0], &[1], &[2, 3]]);
        let plan = grid.plan((700., 400.), GAP, 1., 3);
        assert_eq!(
            placed(&plan),
            [(346., vec![(0, 400.)]), (346., vec![(3, 400.)])]
        );
        assert!(grid.hidden(1) && grid.hidden(2) && !grid.hidden(3));
        let plan = grid.plan((100., 100.), GAP, 1., 1);
        assert_eq!(placed(&plan), [(100., vec![(1, 100.)])]);
        grid.plan((1600., 900.), GAP, 1., 0);
        assert!((0..4).all(|pane| !grid.hidden(pane)));
    }

    #[test]
    fn a_side_panel_leaves_room_for_the_rounded_gaps_at_default_zoom() {
        let mut grid = grid(&[&[0], &[1]]);
        let scale = 1.1;
        let gap = (GAP * scale).round() / scale;
        let width = grid.least_width(gap);
        let plan = grid.plan((width, 700.), gap, scale, 1);
        assert_eq!(plan.columns.len(), 2);
        let narrow = grid.plan((width - 1., 700.), gap, scale, 1);
        assert_eq!(narrow.columns.len(), 1);
    }

    #[test]
    fn an_edge_moves_alone_and_parts_end_on_whole_pixels() {
        let mut grid = grid(&[&[0], &[1], &[2]]);
        let size = (1400., 700.);
        let plan = grid.plan(size, GAP, 1.375, 0);
        grid.widen(&plan, 0, 560.);
        let wide = grid.plan(size, GAP, 1.375, 0);
        let widths: Vec<f32> = wide.columns.iter().map(|column| column.width).collect();
        assert!((widths[0] - 560.).abs() < 1., "{widths:?}");
        assert!((widths[2] - plan.columns[2].width).abs() < 1., "{widths:?}");
        assert!((widths.iter().sum::<f32>() + 2. * GAP - 1400.).abs() < 1.);
        for width in widths {
            let pixels = width * 1.375;
            assert!((pixels - pixels.round()).abs() < 0.01, "{width}");
        }
    }

    #[test]
    fn closing_a_pane_gives_its_room_and_the_focus_to_the_nearest() {
        let mut grid = grid(&[&[0], &[1, 2], &[3]]);
        assert_eq!(grid.remove(1), 2);
        assert_eq!(grid.remove(2), 0);
        assert_eq!(grid.remove(0), 3);
        let plan = grid.plan((900., 700.), GAP, 1., 3);
        assert_eq!(placed(&plan), [(900., vec![(3, 700.)])]);
    }

    #[test]
    fn a_small_share_still_gets_the_least() {
        let mut grid = grid(&[&[0], &[1], &[2]]);
        let columns = vec![
            (0.1, vec![(0, 1.)]),
            (0.45, vec![(1, 1.)]),
            (0.45, vec![(2, 1.)]),
        ];
        grid.with_shares(columns);
        let plan = grid.plan((1356., 700.), GAP, 1., 0);
        let widths: Vec<f32> = plan.columns.iter().map(|column| column.width).collect();
        assert_eq!(widths, [340., 500., 500.]);
    }
}
