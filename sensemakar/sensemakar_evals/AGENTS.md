# Sensemakar evals

This crate assesses model output against fixture-backed rubrics and records the
verdicts for comparison.

## Where to look

| Task | Start here |
| --- | --- |
| Add a case | [Blueprints](blueprints/), [fixtures](fixtures/), and the matching [task test](tests/) |
| Change blueprint parsing or fixture resolution | [`src/rubric.rs`](src/rubric.rs) |
| Change judge input or scoring | [Harness](src/harness.rs), [judge](src/judge.rs), [judge prompt](templates/judge/llm_as_judge.md) |
| Change provider selection | [Model selection](src/model_select.rs), [suite configuration](tests/common/mod.rs) |
| Change CLI or results | [CLI dispatch](src/bin/sensemakar_evals.rs), [persistence and reporting](src/report.rs) |

## Local contracts

- Fixture paths resolve relative to the blueprint, and fixtures deserialize as
  each task's input type. For a new case, follow the [theme merge example](tests/theme_merger.rs):
  run the real task, send its input and output to `evaluate_case`, then call
  `record_and_assert`.
- Use observable `should` and `should_not` criteria. An empty judge verdict
  scores `1.0`; it is not evidence that any criterion passed.
- The suite selects candidate and judge independently with
  `SENSEMAKAR_EVAL_MODEL_*` and `SENSEMAKAR_JUDGE_MODEL_*`. Both default to local
  Ollama `qwen3-long`. These are model-backed tests, not offline checks.
- CLI `run` generates and judges; `judge` grades saved input/output without
  rerunning the candidate; `report` reads saved verdicts without calling a
  model. `run` and `judge` print a below-threshold score without failing the
  process; use the suite or inspect the verdict when enforcing a threshold.

## Checks

From the repository root:

```sh
cargo test -p sensemakar_evals --test theme_merger
cargo run -p sensemakar_evals -- report
```

The suite and CLI use a shared `0.75` default threshold and a results directory
under this crate's `target/`. Generate results before running `report`.
