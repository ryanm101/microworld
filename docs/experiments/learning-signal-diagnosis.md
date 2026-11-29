# Learning Signal Diagnosis: Why Doesn't Learning Beat Random?

Every acceptance-criteria gap that depends on tabular SARSA learning
something useful (Survival, Cooperation, Technology, Culture) came back
null even after the hunter-gatherer foraging confound was fixed
project-wide.
This is a diagnostic investigation into *why*, instrumenting the real
B5.3 tick loop (`applications/experiment-runner/src/lib.rs`'s
`#[cfg(test)]` module — `diagnostic_tabular_state_revisitation_and_reward_trend`,
`diagnostic_action_distribution_tabular_vs_random`,
`diagnostic_three_way_survival_comparison_random_tabular_linear`).

## What was measured (real numbers, seed 100, 20 founders, 1 region unless noted)

**State-space revisitation is NOT near-zero.** Hypothesis "the 64-input
state space is too sparse for an exact-match table to ever generalize"
predicted near-zero revisitation. Measured: **29.8% of decisions hit an
already-visited (state, action) pair** (10,937 new entries out of
15,576 decisions, summed across 20 founders, each starting from a
blank per-individual Q-table — no table is ever shared or inherited
across individuals or generations). This rules out extreme state-space
sparsity as *the* bottleneck, though revisits-per-entry are still low
(mean lifespan 778.8 ticks ÷ ~547 distinct states per founder ≈ 1-2
extra visits per entry — likely too few repetitions for a
`learning_rate: 0.1` incremental TD update to fully converge, but not
"never gets a chance to learn at all").

**Reward does not improve within an individual's own lifetime.** Mean
reward per tick: -0.00251 (first half of life) → -0.00374 (second
half) — slightly *worse*, not better. This is at minimum confounded by
aging (pain/health decline approaching death dominates late-life
reward regardless of policy quality) and does not, by itself, prove no
learning occurred.

**A function-approximating architecture does not fix it — it makes it
worse.** `LinearBrain` generalizes via shared weights across similar
inputs instead of needing exact-state repeats, which should resolve a
pure sample-efficiency problem. Measured 3-way survival rate (5 seeds,
1,000 ticks, 6 regions, 20 founders/region — the real B5.3 scale):

| Brain | Survival rate (mean of 5 seeds) | Welch's t vs. random |
|---|---|---|
| Random | 0.2433 | — |
| Tabular SARSA | 0.1250 | -2.57 |
| Linear | 0.0767 | -6.27 |

Linear is not just worse than random — it's worse than tabular, and by
a *larger*, more significant margin. This refutes "tabular's exact-state
matching is the bottleneck" as the primary explanation: a brain without
that specific limitation performs even worse.

**Tabular does learn something real about when to eat — but it doesn't
help overall survival.** Action-distribution over a single seed/region
(20 founders): tabular attempts `Ingest` *less* often than random (2.6%
of actions vs. 4.0%) but succeeds *far* more often when it does
(9.3% success rate vs. random's 1.0% — a real, roughly 9x improvement
in positioning for food). This is genuine evidence of learning. At the
same time, tabular's action mix is heavily skewed toward `Move`
(50.8% of actions vs. random's roughly-uniform ~14%), and its
population-level survival rate in the broader 5-seed comparison above
is still *lower* than random's, not higher.

(Numbers in this doc differ from the currently-saved
`docs/experiments/survival-learning-comparison.md`, which predates the
Pleasure field, Strike/Manipulate/PhysicalInteraction actions, smell
sense, and production spatial-memory wiring landing afterward — that
report is now stale and would need regenerating separately; it is not
what this diagnosis is built on.)

## Honest conclusion: inconclusive, not resolved to one cause

This investigation **rules out** pure state-space sparsity as the sole
explanation (revisitation is real) and **rules out** "a non-tabular
architecture would obviously fix it" (Linear is worse, not better). It
**confirms** some genuine learning is happening (the 9x ingest-success
improvement). What it does **not** resolve is why that genuine learning
doesn't translate into better overall survival — the two leading
remaining candidates, neither confirmed nor ruled out here:

1. **The learned policy over-invests in movement at the expense of
   something not well captured by the immediate reward delta** — e.g.
   if movement itself isn't separately metered against `Ingest`'s
   occasional payoff, a brain that moves 3-4x more than random to
   achieve a modest foraging-success improvement could still come out
   behind on net energy/risk, while random's lower movement rate
   "wastes" less.
2. **Per-individual, from-scratch learning with no cross-generation
   transfer is simply too sample-starved** to produce a net-beneficial
   policy before death, regardless of architecture — ~780 ticks of
   experience, started blank every single generation, may not be
   enough runway for *any* architecture to reliably out-learn random
   exploration's "free" broad coverage of the environment.

Per this project's standing discipline, no fix was implemented against
an unconfirmed diagnosis — speculatively tuning hyperparameters without
a clear causal story would risk producing a result that looks better
by chance rather than for a understood reason. The two most promising
next steps, neither attempted here: (a) directly measure net
energy/movement cost accounting across the two conditions to test
candidate 1, and (b) the already-identified, still-unfixed gap that no
individual has any heritable variation in learning hyperparameters —
testing candidate 2 would need either a much longer-lived population or
some form of cross-generation Q-table/policy transfer, both of which
are design decisions for the user to make, not something to add
speculatively.

## Reproducing this

```
cargo test -p experiment-runner --release --lib diagnostic -- --nocapture
```

All three diagnostic tests are deterministic given their fixed seed and
produce the exact numbers quoted above.
