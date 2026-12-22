//! Opt-in visual regression fixture. Stored outputs only, no execution.
use super::*;
const SAMPLE: &str = r###"{
 "cells": [
  {
   "cell_type": "markdown",
   "id": "intro",
   "metadata": {},
   "source": [
    "# Motion study\n",
    "\n",
    "Compare frame budgets and sample a **cubic ease-out** curve for the editor."
   ]
  },
  {
   "cell_type": "code",
   "id": "budget",
   "metadata": {},
   "execution_count": 1,
   "source": [
    "def frame_budget(rate):\n",
    "    return 1000 / rate\n",
    "\n",
    "for rate in (60, 120, 144):\n",
    "    print(f\"{rate:>3} Hz   {frame_budget(rate):5.2f} ms\")"
   ],
   "outputs": [
    {
     "output_type": "stream",
     "name": "stdout",
     "text": [
      " 60 Hz   16.67 ms\n",
      "120 Hz    8.33 ms\n",
      "144 Hz    6.94 ms\n"
     ]
    }
   ]
  },
  {
   "cell_type": "markdown",
   "id": "curve",
   "metadata": {},
   "source": [
    "## Cubic easing\n",
    "\n",
    "Normalize each sample between `0` and `1` before applying the curve."
   ]
  },
  {
   "cell_type": "code",
   "id": "sample",
   "metadata": {},
   "execution_count": 2,
   "source": [
    "def ease_out(t):\n",
    "    return 1 - (1 - t) ** 3\n",
    "\n",
    "[round(ease_out(i / 5), 3) for i in range(6)]"
   ],
   "outputs": [
    {
     "output_type": "execute_result",
     "execution_count": 2,
     "data": {
      "text/plain": "[0.0, 0.488, 0.784, 0.936, 0.992, 1.0]"
     },
     "metadata": {}
    }
   ]
  },
  {
   "cell_type": "code",
   "id": "next",
   "metadata": {},
   "execution_count": null,
   "source": [],
   "outputs": []
  }
 ],
 "metadata": {
  "kernelspec": {
   "name": "python3",
   "language": "python",
   "display_name": "Python 3"
  },
  "language_info": {
   "name": "python"
  }
 },
 "nbformat": 4,
 "nbformat_minor": 5
}"###;

impl App {
    pub(crate) fn prepare_notebook_capture(&mut self, ctx: &Context) {
        let temp = tempfile::Builder::new()
            .prefix("oxide-visual-notebook-")
            .tempdir()
            .expect("create notebook fixture");
        let root = temp.path().join("aurora");
        std::fs::create_dir(&root).expect("create notebook project");
        let path = root.join("analysis.ipynb");
        std::fs::write(&path, SAMPLE).expect("write fixture");
        let prefs = Settings {
            auto_tools: false,
            sticky_scroll: false,
            ..Default::default()
        };
        *self = App::configured(ctx, root, vec![path.clone()], None, true, prefs);
        self.visual_test = true;
        self.ts_partial = Some(false);
        self.trusted = true;
        self.banner = false;
        self.notebooks.fixture = Some(temp);
        self.ensure_notebook(self.current());
        if std::env::var_os("OXIDE_NOTEBOOK_EDIT").is_some() {
            self.notebooks.books.get_mut(&path).unwrap().select(1, true);
        }
    }
    pub(crate) fn notebook_capture_ready(&self) -> bool {
        self.notebooks.fixture.is_some()
            && self.active_notebook()
            && !self.project.indexing
            && self.notebooks.books.len() == 1
    }
}
