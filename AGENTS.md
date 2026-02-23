# wd2sql Engineering Agents Notes

This file defines the project-specific workflow for future edits.

## Default workflow for each iteration

1. Start each pass by updating the target section in `IMPROVEMENT_PLAN.md`.
2. Implement only the currently selected unchecked iteration items.
3. Add/adjust tests so regressions are likely to be caught early.
4. Update `IMPROVEMENT_PLAN.md`:
   - mark completed checklist items,
   - add or extend the iteration handoff notes,
   - call out risks and any known follow-up work.
5. Before finishing, summarize:
   - touched files,
   - notable behavior changes,
   - skipped tasks (if any) and why.

## Required handoff pattern (for every iteration)

At the end of each iteration, add a short note under the iteration section with:

- what was implemented,
- how it was validated (or why not validated),
- what is still risky,
- what should be done next if the team continues immediately.

## Future-iteration priorities

- Iteration 2: fail semantics and error accounting should become non-silent and produce non-zero exit codes on import problems.
- Iteration 3: decide and implement explicit handling for non-English `MultilingualText` values, and prevent false positives in `none`.
- Iteration 4: add durability mode with schema metadata and indexed strategy review.
- Iteration 5: modernize CI/dependency posture and support reproducible installs.
- Iteration 6: improve CLI/README operational guidance.
- Nice-to-have backlog items remain valid (checkpointing, prepared statement optimization, language selection flags).

