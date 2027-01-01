//! Settled rows of a streaming table are reused between frames, and a reused row paints exactly
//! what a freshly built one would.

use rune::{Cx, Env, GrowthSpec, Runtime, col};

use super::super::*;

const FRAME: f64 = 1.0 / 60.0;

struct Doc {
    src: String,
    style: MarkdownStyle,
    motion: bool,
    windowed: bool,
    /// Builds every row on every frame, as the reference for row reuse.
    fresh: bool,
}

fn view(d: &Doc, _: &mut Cx<Doc>) -> El {
    let mut md = Markdown::new(d.src.as_str()).streaming(true).streaming_motion(d.motion).windowed(d.windowed);
    if d.fresh {
        // Decorates nothing, but a capturing callback without a key keeps rows out of the cache.
        let len = d.src.len();
        md = md.on_inline_text(move |_, _| {
            std::hint::black_box(len);
            InlineDecorations::default()
        });
    }
    col()
        .w_full()
        .h_full()
        .child(col().key("stack").w_full().growth(GrowthSpec::default()).child(md.render(&d.style).key("md")))
}

fn table(rows: usize) -> String {
    let mut src = String::from("| Name | Value | Note |\n|:--|:-:|--:|\n");
    for i in 0..rows {
        src.push_str(&format!("| row {i} | **{}** | `n{i}` text |\n", i * 7));
    }
    src
}

fn mount(rows: usize, motion: bool, windowed: bool, fresh: bool) -> Runtime<Doc> {
    let style = MarkdownStyle::neutral(true).text_width(600.0);
    let doc = Doc { src: table(rows), style, motion, windowed, fresh };
    let mut rt = Runtime::new(doc, view, (680.0, 900.0), Env::new(true, 2.0));
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(FRAME);
    rt
}

fn painted(rt: &Runtime<Doc>) -> Vec<String> {
    rt.instances.iter().map(|i| format!("{i:?}")).collect()
}

fn placed(rt: &Runtime<Doc>) -> Vec<String> {
    rt.elements().iter().map(|e| format!("{} {:?} {:?} {}", e.path, e.text, e.rect, e.exiting)).collect()
}

/// A document rendered with row reuse beside the same one with every row built fresh.
struct Pair {
    reused: Runtime<Doc>,
    fresh: Runtime<Doc>,
    label: String,
    frame: usize,
}

impl Pair {
    fn new(rows: usize, motion: bool, windowed: bool) -> Self {
        let reused = mount(rows, motion, windowed, false);
        let fresh = mount(rows, motion, windowed, true);
        Self { reused, fresh, label: format!("motion={motion} windowed={windowed}"), frame: 0 }
    }

    fn step(&mut self, what: &str, edit: impl Fn(&mut Runtime<Doc>)) {
        edit(&mut self.reused);
        self.reused.frame(FRAME);
        edit(&mut self.fresh);
        self.fresh.frame(FRAME);
        self.frame += 1;
        let at = format!("{} frame {} ({what})", self.label, self.frame);
        assert!(placed(&self.reused) == placed(&self.fresh), "{at}: layout diverged");
        assert!(painted(&self.reused) == painted(&self.fresh), "{at}: paint diverged");
        assert_eq!(
            format!("{:?}", self.reused.accessibility_tree()),
            format!("{:?}", self.fresh.accessibility_tree()),
            "{at}: accessibility tree diverged",
        );
    }

    fn stream(&mut self, what: &str, text: &str) {
        let chars: Vec<char> = text.chars().collect();
        for chunk in chars.chunks(4) {
            let chunk: String = chunk.iter().collect();
            self.step(what, |rt| rt.update(|d, _| d.src.push_str(&chunk)));
        }
    }

    fn replace(&mut self, what: &str, from: &str, to: &str) {
        assert!(self.reused.state.src.contains(from), "{what}: {from:?} is not in the source");
        self.step(what, |rt| rt.update(|d, _| d.src = d.src.replacen(from, to, 1)));
        self.rest(what);
    }

    /// Plays the motion an edit starts.
    fn rest(&mut self, what: &str) {
        for _ in 0..12 {
            self.step(what, |rt| rt.invalidate());
        }
    }
}

#[test]
fn reused_rows_paint_what_fresh_rows_paint_on_every_frame() {
    for (rows, motion, windowed) in [(12, true, false), (12, false, false), (48, true, true)] {
        let mut p = Pair::new(rows, motion, windowed);
        p.stream("plain rows", "| a | b | c |\n| d | e | f |\n");
        p.stream("widening cell", "| a much longer cell that widens its column | x | y |\n");
        p.stream("incomplete row", "| only one cell");
        p.stream("row completed", " | two | three |\n");
        p.replace("alignment", "|:--|:-:|--:|", "|--:|:--|:-:|");
        p.replace("edited cell", "| row 3 |", "| row three, edited in place |");
        p.replace("same-width edit", "`n5` text", "`n5` next");
        for w in [520.0, 760.0] {
            p.step("resize", |rt| rt.set_viewport((w, 900.0), 2.0));
            p.rest("resize");
        }
        p.stream("after edits", "| g | h | i |\n\ntext below the table\n");
    }
}

/// Nodes rebuilt by one streamed token in a table of `rows` settled rows.
fn rebuilt_by_a_token(rows: usize, motion: bool) -> usize {
    let mut rt = mount(rows, motion, false, false);
    for token in ["| tail", " x"] {
        rt.update(|d, _| d.src.push_str(token));
        rt.frame(FRAME);
    }
    rt.core().tree.iter_present_nodes().filter(|n| n.rebuilt()).count()
}

#[test]
fn a_streamed_token_rebuilds_no_settled_row() {
    for motion in [true, false] {
        let [few, many] = [40, 90].map(|rows| rebuilt_by_a_token(rows, motion));
        // Only the rule between two rows is still built with the table.
        assert!(many <= few + 50, "motion={motion}: 50 more settled rows took {few} -> {many} rebuilt nodes",);
    }
}

#[test]
fn rows_of_a_table_plan_are_reused_when_the_view_rebuilds() {
    let plan = Markdown::new(table(20)).table_plan(0, &MarkdownStyle::neutral(true).text_width(600.0)).unwrap();
    let pieces = |p: &TablePlan, _: &mut Cx<TablePlan>| {
        (0..p.body_row_count()).fold(col().w(600.0).child(p.render_header()), |c, i| c.child(p.render_body_row(i)))
    };
    let mut rt = Runtime::new(plan, pieces, (680.0, 900.0), Env::new(true, 2.0));
    for _ in 0..3 {
        rt.invalidate();
        rt.frame(FRAME);
    }
    let cells = rt.core().tree.iter_present_nodes().filter(|n| n.rebuilt()).count();
    // Each piece's frame is built with the view; the row inside it, with its three cells, is not.
    assert!(cells < 21 * 4, "{cells} nodes rebuilt");
}
