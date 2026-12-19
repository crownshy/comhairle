# Sensemakar core

This crate owns model calls, prompt rendering, and interpretation of structured outputs.

## Where to look

| Task | Start here |
| --- | --- |
| Change theme discovery or batch deduplication | [Extraction](src/theme_extraction.rs), [merger](src/theme_merger.rs), [theme prompts](templates/themes/) |
| Change statement classification or assignment | [Classifier](src/statement_classifier.rs), [assigner](src/statement_theme_assigner.rs), [statement prompts](templates/statements/) |
| Change transcript analysis | [Analyzer](src/conversation_analysis.rs), [analysis prompt](templates/conversation_analysis/analyze_transcript.md), [output schema](../sensemakar_types/src/conversation_analysis.rs) |
| Change Thinking Space or WikiPoll output | [Thinking Space](src/thinking_space.rs), [WikiPoll describer](src/wikipoll_describer.rs), [their templates](templates/) |
| Change model construction | [`model_config.rs`](src/model_config.rs) |

## Prompt and output contracts

- Follow the existing operation pattern: render the Askama template as the
  preamble, supply the task data, and use a typed Rig extractor. Check the
  corresponding [shared schema](../sensemakar_types/src/lib.rs) alongside a
  prompt change. Statement and theme embeddings use one JSON value per line;
  the transcript analyzer instead sends one serialized transcript object.
- Theme merge input IDs must be unique, and every ID must occur in exactly one
  output group. Batch extraction gives merge candidates fresh IDs, then omits
  groups that include a seeded theme from the returned new themes. Do not send
  those groups back to callers to be persisted again.
- Transcript citations use the zero-based position in `parts`, the matching
  `speaker_id`, and verbatim text. Do not replace positions with speaker IDs or
  normalize citation quotes separately from the input.

## Checks

From the repository root, target the changed task, for example
`cargo test -p sensemakar theme_merger`. The [test model helper](src/test_helpers.rs)
uses local Ollama with `qwen3-long`; this is not an offline unit check.
