//! Opt-in visual test of the actual test runner using only a temporary copy
//! of the sample interpolation function embedded at build time.
use super::*;

impl App {
    pub(crate) fn prepare_testing_capture(&mut self, ctx: &Context) {
        let dir = tempfile::Builder::new()
            .prefix("oxide-aurora-tests-")
            .tempdir()
            .expect("test fixture directory");
        let sample = include_str!("../examples/aurora/src/animation.ts");
        let start = sample
            .find("export function interpolate")
            .expect("sample function");
        let end = sample.find("export class Timeline").expect("sample class");
        let file = dir.path().join("animation.test.mts");
        let tests = r#"
import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
const start = {x: 0, y: 0};
const end = {x: 80, y: 40};
describe('Interpolation', () => {
    it('starts at the origin', () => assert.deepEqual(interpolate(start, end, 0), start));
    it('reaches the target', () => assert.deepEqual(interpolate(start, end, 1), end));
    it('keeps stationary points fixed', () => assert.deepEqual(interpolate(end, end, .3), end));
});
describe('Motion', () => {
    it('uses cubic easing', () => assert.deepEqual(interpolate(start, end, .5), {x: 70, y: 35}));
    it('can travel in reverse', () => assert.deepEqual(interpolate(end, start, .5), {x: 10, y: 5}));
    it('preserves the path ratio', () => {
        const {x,y}=interpolate(start, end, .75);
        assert.equal(x, y * 2);
    });
});
"#;
        fs::write(&file, format!("{}\n{tests}", &sample[start..end])).expect("write fixture");
        let native = discovery::discover(
            &[file],
            &[dir.path().to_owned()],
            &std::sync::atomic::AtomicBool::new(false),
        );
        self.testing = State {
            indexed: Some(self.project.tree_generation),
            fixture: Some(dir),
            ..Default::default()
        };
        self.testing.index_complete(native);
        self.action(ctx, Action::TestRunAll);
    }
    pub(crate) fn testing_capture_ready(&self) -> bool {
        self.testing.fixture.is_some()
            && self.testing.pending.is_none()
            && !self.testing.running()
            && self.testing.totals.passed == 6
            && self.testing.output.contains("# pass 6")
    }
}
