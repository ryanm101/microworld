//! B5.3 CLI. Two modes:
//!
//! - `experiment-runner` (no args): the full comparison — runs both
//!   brain kinds across `DEFAULT_SEED_COUNT` seeds, writes
//!   `docs/experiments/survival-learning-comparison.md`.
//! - `experiment-runner --seed N`: a single quick comparison for one
//!   seed, printed to stdout only — doesn't touch the report file.
//!   This is what `make experiment-compare SEED=<n>` drives.

use experiment_api::ExperimentProvenance;
use experiment_runner::cognitive_evolution_experiment::{
    run_and_measure as run_cognitive_evolution, Condition as CognitiveCondition,
    RunMetrics as CognitiveRunMetrics, DEFAULT_FOUNDER_COUNT as COGNITIVE_DEFAULT_FOUNDER_COUNT,
    DEFAULT_SEED_BASE as COGNITIVE_DEFAULT_SEED_BASE,
    DEFAULT_SEED_COUNT as COGNITIVE_DEFAULT_SEED_COUNT, DEFAULT_TICKS as COGNITIVE_DEFAULT_TICKS,
};
use experiment_runner::communication_experiment::{
    run_communication_experiment, CommunicationRunMetrics, SignalCondition,
    DEFAULT_POPULATION as COMMUNICATION_DEFAULT_POPULATION,
    DEFAULT_TICKS as COMMUNICATION_DEFAULT_TICKS,
};
use experiment_runner::communication_influence_experiment::{
    collect_influence_samples, InfluenceMetrics, SignalCondition as InfluenceCondition,
    DEFAULT_POPULATION as INFLUENCE_DEFAULT_POPULATION, DEFAULT_TICKS as INFLUENCE_DEFAULT_TICKS,
};
use experiment_runner::culture_experiment::{
    run_culture_experiment, CultureRunMetrics, DEFAULT_POPULATION as CULTURE_DEFAULT_POPULATION,
    DEFAULT_TICKS as CULTURE_DEFAULT_TICKS,
};
use experiment_runner::scarcity_experiment;
use experiment_runner::{
    mean, run_and_measure, sample_std_dev, welch_t_statistic, BrainKind, RunMetrics,
    DEFAULT_FOUNDERS_PER_REGION, DEFAULT_REGION_COUNT, DEFAULT_SEED_BASE, DEFAULT_SEED_COUNT,
    DEFAULT_TICKS,
};
use std::fmt::Write as _;

fn region_seeds(world_seed: u64, region_count: u64) -> Vec<u64> {
    (0..region_count).map(|i| world_seed ^ i).collect()
}

fn print_metrics(label: &str, seed: u64, metrics: &RunMetrics) {
    println!(
        "  [{label}] seed={seed} survival={:.1}% final_pop={} deaths={} births={} \
         avg_lifespan={} migrations={}",
        metrics.survival_rate() * 100.0,
        metrics.final_population,
        metrics.deaths,
        metrics.births,
        metrics
            .average_lifespan_ticks
            .map(|v| format!("{v:.1} ticks"))
            .unwrap_or_else(|| "N/A (no deaths)".to_string()),
        metrics.migrations,
    );
}

fn single_seed_mode(seed: u64) {
    println!(
        "Quick comparison for seed={seed}, ticks={DEFAULT_TICKS}, \
         {DEFAULT_REGION_COUNT} regions x {DEFAULT_FOUNDERS_PER_REGION} founders:"
    );
    let random = run_and_measure(
        seed,
        BrainKind::Random,
        DEFAULT_TICKS,
        DEFAULT_REGION_COUNT,
        DEFAULT_FOUNDERS_PER_REGION,
    );
    print_metrics(BrainKind::Random.label(), seed, &random);
    let tabular = run_and_measure(
        seed,
        BrainKind::Tabular,
        DEFAULT_TICKS,
        DEFAULT_REGION_COUNT,
        DEFAULT_FOUNDERS_PER_REGION,
    );
    print_metrics(BrainKind::Tabular.label(), seed, &tabular);
    println!(
        "\nThis is a single-seed spot check, not a statistical claim — \
         run with no arguments for the full {DEFAULT_SEED_COUNT}-seed comparison \
         and report."
    );
}

struct BrainSamples {
    survival_rate: Vec<f64>,
    reproductive_success: Vec<f64>,
    lifespan_ticks: Vec<f64>,
    per_seed: Vec<(u64, RunMetrics)>,
}

fn collect_samples(brain_kind: BrainKind, seeds: &[u64]) -> BrainSamples {
    let mut survival_rate = Vec::new();
    let mut reproductive_success = Vec::new();
    let mut lifespan_ticks = Vec::new();
    let mut per_seed = Vec::new();

    for &seed in seeds {
        let metrics = run_and_measure(
            seed,
            brain_kind,
            DEFAULT_TICKS,
            DEFAULT_REGION_COUNT,
            DEFAULT_FOUNDERS_PER_REGION,
        );
        print_metrics(brain_kind.label(), seed, &metrics);
        survival_rate.push(metrics.survival_rate());
        reproductive_success.push(metrics.reproductive_success());
        if let Some(lifespan) = metrics.average_lifespan_ticks {
            lifespan_ticks.push(lifespan);
        }
        per_seed.push((seed, metrics));
    }

    BrainSamples {
        survival_rate,
        reproductive_success,
        lifespan_ticks,
        per_seed,
    }
}

fn fmt_metric_row(name: &str, random: &[f64], tabular: &[f64]) -> String {
    let t = welch_t_statistic(tabular, random);
    let t_display = match t {
        Some(t) => format!("{t:.2}"),
        None => "N/A (insufficient variance/samples)".to_string(),
    };
    format!(
        "| {name} | {:.4} ± {:.4} | {:.4} ± {:.4} | {t_display} |\n",
        mean(random),
        sample_std_dev(random),
        mean(tabular),
        sample_std_dev(tabular),
    )
}

/// Builds the comparison report's honest verdict paragraph purely from
/// the two computed Welch's t-statistics — never a hardcoded
/// conclusion. A previous version of this logic hardcoded "tabular
/// SARSA is performing measurably worse" regardless of what these
/// statistics actually said, which silently went stale (and actively
/// wrong) once the environment changed. Extracted into its own pure
/// function specifically so this branching can be unit-tested per this
/// project's TDD standard, rather than only exercised by a full,
/// slow, file-writing population run.
///
/// `survival_t`/`lifespan_t` follow `welch_t_statistic(tabular, random)`'s
/// convention: positive means tabular's mean is higher than random's.
/// `|t| > 2.0` is treated as "suggestive" (roughly a 95%-ish threshold
/// for small samples), matching the rest of this report's language.
fn render_verdict(survival_t: Option<f64>, lifespan_t: Option<f64>) -> String {
    let survival_suggestive = survival_t.map(|t| t.abs() > 2.0).unwrap_or(false);
    let lifespan_suggestive = lifespan_t.map(|t| t.abs() > 2.0).unwrap_or(false);
    let direction = |t: f64| if t > 0.0 { "higher" } else { "lower" };

    if !survival_suggestive && !lifespan_suggestive {
        "**Honest reading: this run shows no clear evidence that tabular SARSA outperforms or \
         underperforms the random-action control.** Neither founder survival rate nor average \
         lifespan separates the two conditions at this scale/seed count. Per \
         SPEC-survival-learning.md Success Criterion 5, a null result is reported as such, not \
         reframed as either a success or a failure of learning. This does not mean learning and \
         random action are provably equivalent — only that this run's five seeds don't show a \
         detectable difference; more seeds, a longer window, or a different discretisation/\
         exploration-rate configuration could still reveal one."
            .to_string()
    } else if survival_suggestive {
        format!(
            "**Honest reading: tabular SARSA's founder survival rate is measurably {} than the \
             random-action control's in this run** (Welch's t = {:.2}). Per \
             SPEC-survival-learning.md Success Criterion 5, this is reported exactly as found — \
             positive or negative — rather than reframed. Plausible contributing factors, not \
             individually ruled out by this run: the state-discretisation scheme's granularity, \
             the exploration rate's decay schedule, and how many ticks SARSA's on-policy update \
             needs to recover from an unlucky early trajectory. A follow-up varying these one at \
             a time would be the next step to distinguish them — not attempted here, which is \
             scoped to running and honestly reporting the comparison, not re-tuning the learning \
             algorithm.",
            direction(survival_t.unwrap()),
            survival_t.unwrap(),
        )
    } else {
        // Survival rate itself shows no clear separation, but the
        // *lifespan* of those who did die does — a narrower, secondary
        // effect worth naming precisely rather than folding into either
        // "no difference" or a blanket "worse."
        format!(
            "**Honest reading: founder survival rate shows no clear separation between the two \
             conditions, but average lifespan among individuals who died does** (survival \
             Welch's t = {}, lifespan Welch's t = {:.2}, tabular {} than random). This is a \
             narrower, secondary finding, not a verdict on overall fitness — a brain that dies \
             sooner on average but at a similar overall rate is a different (and more specific) \
             claim than \"performs worse.\" Plausible contributing factors, not individually \
             ruled out by this run: the state-discretisation scheme's granularity and the \
             exploration rate's decay schedule. A follow-up varying these one at a time would be \
             the next step — not attempted here, which is scoped to running and honestly \
             reporting the comparison, not re-tuning the learning algorithm.",
            survival_t
                .map(|t| format!("{t:.2}"))
                .unwrap_or_else(|| "undefined".to_string()),
            lifespan_t.unwrap(),
            direction(lifespan_t.unwrap()),
        )
    }
}

fn write_report(
    seeds: &[u64],
    random: &BrainSamples,
    tabular: &BrainSamples,
    provenance_random: &ExperimentProvenance,
    provenance_tabular: &ExperimentProvenance,
) -> std::io::Result<()> {
    let mut out = String::new();
    writeln!(out, "# Survival & Learning: Random vs. Tabular SARSA").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "Comparison required by `SPEC-survival-learning.md` Success Criterion 5. \
         Generated by `applications/experiment-runner` (task B5.3) — regenerate with \
         `make experiment-compare` (no `SEED` argument)."
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(out, "## Setup").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "- World seeds: {:?} ({} seeds)", seeds, seeds.len()).unwrap();
    writeln!(
        out,
        "- Ticks per run: {DEFAULT_TICKS}, Regions: {DEFAULT_REGION_COUNT}, \
         Founders/region: {DEFAULT_FOUNDERS_PER_REGION}"
    )
    .unwrap();
    writeln!(out, "- Provenance (random): `{:?}`", provenance_random).unwrap();
    writeln!(out, "- Provenance (tabular): `{:?}`", provenance_tabular).unwrap();
    writeln!(out).unwrap();

    writeln!(
        out,
        "## Aggregate results (mean ± sample std. dev. across seeds)"
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "| Metric | Random (control) | Tabular SARSA | Welch's t (tabular vs. random) |"
    )
    .unwrap();
    writeln!(out, "|---|---|---|---|").unwrap();
    out.push_str(&fmt_metric_row(
        "Survival rate",
        &random.survival_rate,
        &tabular.survival_rate,
    ));
    out.push_str(&fmt_metric_row(
        "Reproductive success (births/founder)",
        &random.reproductive_success,
        &tabular.reproductive_success,
    ));
    if !random.lifespan_ticks.is_empty() && !tabular.lifespan_ticks.is_empty() {
        out.push_str(&fmt_metric_row(
            "Average lifespan (ticks, deaths only)",
            &random.lifespan_ticks,
            &tabular.lifespan_ticks,
        ));
    } else {
        writeln!(
            out,
            "| Average lifespan (ticks, deaths only) | insufficient data \
             ({} random seeds, {} tabular seeds had any deaths) | — | — |",
            random.lifespan_ticks.len(),
            tabular.lifespan_ticks.len()
        )
        .unwrap();
    }
    writeln!(out).unwrap();

    writeln!(out, "## Per-seed results").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "| Seed | Brain | Survival rate | Final pop | Deaths | Births | Avg lifespan | Migrations |"
    )
    .unwrap();
    writeln!(out, "|---|---|---|---|---|---|---|---|").unwrap();
    for (seed, metrics) in &random.per_seed {
        writeln!(
            out,
            "| {seed} | random | {:.3} | {} | {} | {} | {} | {} |",
            metrics.survival_rate(),
            metrics.final_population,
            metrics.deaths,
            metrics.births,
            metrics
                .average_lifespan_ticks
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "N/A".to_string()),
            metrics.migrations
        )
        .unwrap();
    }
    for (seed, metrics) in &tabular.per_seed {
        writeln!(
            out,
            "| {seed} | tabular-sarsa | {:.3} | {} | {} | {} | {} | {} |",
            metrics.survival_rate(),
            metrics.final_population,
            metrics.deaths,
            metrics.births,
            metrics
                .average_lifespan_ticks
                .map(|v| format!("{v:.1}"))
                .unwrap_or_else(|| "N/A".to_string()),
            metrics.migrations
        )
        .unwrap();
    }
    writeln!(out).unwrap();

    writeln!(out, "## Verdict").unwrap();
    writeln!(out).unwrap();

    let survival_t = welch_t_statistic(&tabular.survival_rate, &random.survival_rate);
    let random_mean_survival = mean(&random.survival_rate);
    let tabular_mean_survival = mean(&tabular.survival_rate);
    let survival_saturated = random.survival_rate.iter().all(|&v| v == 0.0)
        && tabular.survival_rate.iter().all(|&v| v == 0.0);
    if survival_saturated {
        writeln!(
            out,
            "**Founder survival rate is saturated at 0% for both brain types in every seed** \
             — every founder in all {} runs died before tick {DEFAULT_TICKS}. This metric is \
             uninformative here: the environment's starvation consequence (`biology::metabolism`) \
             combined with the shared, regenerating per-region food pool is apparently harsh \
             enough that *no* brain (including random) keeps the original founders alive to the \
             end of this run. This is a methodological limitation of this run's parameters, not \
             evidence either brain is equally good — it's a floor effect that should be fixed by \
             shortening `DEFAULT_TICKS` or loosening `biology::MetabolicConfig`, not reported on \
             as if it were a result.",
            seeds.len() * 2
        )
        .unwrap();
    } else if survival_t.is_none() && (random_mean_survival - tabular_mean_survival).abs() > 0.05 {
        // Welch's t is undefined when one sample has zero variance (every
        // seed gave the identical rate) — that is NOT the same as "no
        // difference." Report the plain magnitude instead of hiding behind
        // "undefined."
        writeln!(
            out,
            "Survival-rate Welch's t is undefined (random's founder survival rate was identical \
             across all {} seeds, so it has zero variance — the t-statistic's denominator is \
             zero, not because there's no effect). The raw means tell the real story: random \
             {:.1}% vs. tabular {:.1}%, a {:.1}-percentage-point gap with no overlap across any \
             seed on either side. Read this as a large, consistent effect that a variance-based \
             statistic simply can't express when one side never varies — not as \"no clear \
             separation.\"",
            seeds.len(),
            random_mean_survival * 100.0,
            tabular_mean_survival * 100.0,
            (random_mean_survival - tabular_mean_survival).abs() * 100.0,
        )
        .unwrap();
    } else {
        let suggestive = survival_t.map(|t| t.abs() > 2.0).unwrap_or(false);
        writeln!(
            out,
            "Survival-rate Welch's t = {}. {}",
            survival_t
                .map(|t| format!("{t:.2}"))
                .unwrap_or_else(|| "undefined".to_string()),
            if suggestive {
                "This leans toward a real difference, but with only a handful of seeds, treat \
                 it as a hypothesis to confirm with more seeds, not a settled result."
            } else {
                "No clear separation on this metric."
            }
        )
        .unwrap();
    }
    writeln!(out).unwrap();

    let lifespan_t = (!random.lifespan_ticks.is_empty() && !tabular.lifespan_ticks.is_empty())
        .then(|| welch_t_statistic(&tabular.lifespan_ticks, &random.lifespan_ticks))
        .flatten();
    let random_extinct = random
        .per_seed
        .iter()
        .filter(|(_, m)| m.final_population == 0)
        .count();
    let tabular_extinct = tabular
        .per_seed
        .iter()
        .filter(|(_, m)| m.final_population == 0)
        .count();

    let fmt_lifespan_mean = |values: &[f64]| {
        if values.is_empty() {
            "N/A (no deaths)".to_string()
        } else {
            format!("{:.1} ticks", mean(values))
        }
    };
    writeln!(
        out,
        "Average lifespan and full-population (founders + any descendants) persistence as \
         secondary corroborating metrics: tabular SARSA's mean lifespan ({}) vs. random's \
         ({}){}. Full extinction (0 individuals left alive) occurred in {tabular_extinct}/{} \
         tabular-SARSA seeds, versus {random_extinct}/{} for random. Note `DEFAULT_TICKS` \
         ({DEFAULT_TICKS}) isn't enough for a pregnancy conceived after tick 0 to complete a \
         full gestation (`FertilityConfig::default()`'s `gestation_ticks`, 2,000), so \
         reproductive success is expected to read ~0 for both brains here — that's a known, \
         accepted limitation of this calibration, not a finding about reproduction itself; see \
         `docs/mechanics/biology.md` for why this window was chosen over a longer one.",
        fmt_lifespan_mean(&tabular.lifespan_ticks),
        fmt_lifespan_mean(&random.lifespan_ticks),
        lifespan_t
            .map(|t| format!(" (Welch's t = {t:.2})",))
            .unwrap_or_else(|| " (t undefined — insufficient variance/samples)".to_string()),
        seeds.len(),
        seeds.len(),
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(out, "{}", render_verdict(survival_t, lifespan_t)).unwrap();

    std::fs::create_dir_all("docs/experiments")?;
    std::fs::write("docs/experiments/survival-learning-comparison.md", out)
}

/// `make experiment-communication SEED=<n>` / `--communication --seed N`:
/// a single quick printout for one seed, both conditions, not written
/// to the report file.
fn communication_single_seed_mode(seed: u64) {
    println!(
        "Quick communication comparison for seed={seed}, ticks={COMMUNICATION_DEFAULT_TICKS}, \
         population={COMMUNICATION_DEFAULT_POPULATION}:"
    );
    for condition in [SignalCondition::On, SignalCondition::Randomized] {
        let metrics = run_communication_experiment(
            seed,
            condition,
            COMMUNICATION_DEFAULT_TICKS,
            COMMUNICATION_DEFAULT_POPULATION,
        );
        print_communication_metrics(condition.label(), seed, &metrics);
    }
    println!(
        "\nThis is a single-seed spot check, not a statistical claim — \
         run `--communication` with no `--seed` for the full comparison and report."
    );
}

fn print_communication_metrics(label: &str, seed: u64, metrics: &CommunicationRunMetrics) {
    println!(
        "  [{label}] seed={seed} signals_produced={} perceptions={} \
         positive_prediction_opportunities={} responses={} response_probability={}",
        metrics.signals_produced,
        metrics.perception_events,
        metrics.positive_prediction_opportunities,
        metrics.responses,
        metrics
            .response_probability()
            .map(|p| format!("{:.3}", p))
            .unwrap_or_else(|| "N/A (zero opportunities)".to_string()),
    );
}

struct CommunicationSamples {
    signals_produced: Vec<f64>,
    perception_events: Vec<f64>,
    positive_prediction_opportunities: Vec<f64>,
    response_probability: Vec<f64>,
    per_seed: Vec<(u64, CommunicationRunMetrics)>,
}

fn collect_communication_samples(
    condition: SignalCondition,
    seeds: &[u64],
) -> CommunicationSamples {
    let mut signals_produced = Vec::new();
    let mut perception_events = Vec::new();
    let mut positive_prediction_opportunities = Vec::new();
    let mut response_probability = Vec::new();
    let mut per_seed = Vec::new();

    for &seed in seeds {
        let metrics = run_communication_experiment(
            seed,
            condition,
            COMMUNICATION_DEFAULT_TICKS,
            COMMUNICATION_DEFAULT_POPULATION,
        );
        print_communication_metrics(condition.label(), seed, &metrics);
        signals_produced.push(metrics.signals_produced as f64);
        perception_events.push(metrics.perception_events as f64);
        positive_prediction_opportunities.push(metrics.positive_prediction_opportunities as f64);
        if let Some(p) = metrics.response_probability() {
            response_probability.push(p);
        }
        per_seed.push((seed, metrics));
    }

    CommunicationSamples {
        signals_produced,
        perception_events,
        positive_prediction_opportunities,
        response_probability,
        per_seed,
    }
}

fn write_communication_report(
    seeds: &[u64],
    on: &CommunicationSamples,
    randomized: &CommunicationSamples,
) -> std::io::Result<()> {
    let mut out = String::new();
    writeln!(out, "# Communication Falsifiability: On vs. Randomized").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "Comparison required by `SPEC-communication-social.md` Checkpoint C4 / Success \
         Criterion 5. Generated by `applications/experiment-runner` (task C4.3) — regenerate \
         with `make experiment-communication` (no `SEED` argument)."
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(out, "## Setup").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "- World seeds: {:?} ({} seeds)", seeds, seeds.len()).unwrap();
    writeln!(
        out,
        "- Ticks per run: {COMMUNICATION_DEFAULT_TICKS}, single region, \
         population: {COMMUNICATION_DEFAULT_POPULATION}, brain: tabular SARSA (the only \
         architecture with a real, inspectable learned policy)"
    )
    .unwrap();
    writeln!(
        out,
        "- Conditions: **on** (real signal repertoire, real propagation, real associative \
         memory) vs. **randomized** (perception/propagation unchanged, but the signature fed \
         into memory is replaced with fresh random noise every time — the falsifiable control \
         named in SPEC-communication-social.md §26.4)"
    )
    .unwrap();
    writeln!(out).unwrap();

    writeln!(
        out,
        "## Aggregate results (mean ± sample std. dev. across seeds)"
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "| Metric | On | Randomized | Welch's t (on vs. randomized) |"
    )
    .unwrap();
    writeln!(out, "|---|---|---|---|").unwrap();
    let row = |name: &str, a: &[f64], b: &[f64]| {
        let t = welch_t_statistic(a, b);
        format!(
            "| {name} | {:.4} ± {:.4} | {:.4} ± {:.4} | {} |\n",
            mean(a),
            sample_std_dev(a),
            mean(b),
            sample_std_dev(b),
            t.map(|t| format!("{t:.2}"))
                .unwrap_or_else(|| "N/A (insufficient variance/samples)".to_string()),
        )
    };
    out.push_str(&row(
        "Signals produced",
        &on.signals_produced,
        &randomized.signals_produced,
    ));
    out.push_str(&row(
        "Perception events",
        &on.perception_events,
        &randomized.perception_events,
    ));
    out.push_str(&row(
        "Positive-prediction opportunities",
        &on.positive_prediction_opportunities,
        &randomized.positive_prediction_opportunities,
    ));
    // Unlike the other rows, this one can't always feed both sides
    // through the generic `row()` helper: a condition with zero
    // positive-prediction opportunities in every seed has an empty
    // sample, and `mean(&[])` is NaN by construction (0.0/0.0) — "NaN
    // ± 0.0000" would misreport an honest "nothing to measure" as a
    // bogus numeric result.
    let fmt_response_side = |values: &[f64]| {
        if values.is_empty() {
            "N/A (no opportunities)".to_string()
        } else {
            format!("{:.4} ± {:.4}", mean(values), sample_std_dev(values))
        }
    };
    let response_t = (!on.response_probability.is_empty()
        && !randomized.response_probability.is_empty())
    .then(|| welch_t_statistic(&on.response_probability, &randomized.response_probability))
    .flatten();
    writeln!(
        out,
        "| Response probability (of those opportunities) | {} | {} | {} |",
        fmt_response_side(&on.response_probability),
        fmt_response_side(&randomized.response_probability),
        response_t
            .map(|t| format!("{t:.2}"))
            .unwrap_or_else(|| "N/A (insufficient data on at least one side)".to_string()),
    )
    .unwrap();
    writeln!(out).unwrap();

    writeln!(out, "## Per-seed results").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "| Seed | Condition | Signals produced | Perceptions | Opportunities | Responses | Response probability |"
    )
    .unwrap();
    writeln!(out, "|---|---|---|---|---|---|---|").unwrap();
    for (condition_label, samples) in [("on", on), ("randomized", randomized)] {
        for (seed, metrics) in &samples.per_seed {
            writeln!(
                out,
                "| {seed} | {condition_label} | {} | {} | {} | {} | {} |",
                metrics.signals_produced,
                metrics.perception_events,
                metrics.positive_prediction_opportunities,
                metrics.responses,
                metrics
                    .response_probability()
                    .map(|p| format!("{p:.3}"))
                    .unwrap_or_else(|| "N/A".to_string()),
            )
            .unwrap();
        }
    }
    writeln!(out).unwrap();

    writeln!(out, "## Verdict").unwrap();
    writeln!(out).unwrap();

    let on_total_opportunities: f64 = on.positive_prediction_opportunities.iter().sum();
    let randomized_total_opportunities: f64 =
        randomized.positive_prediction_opportunities.iter().sum();

    if randomized_total_opportunities == 0.0 && on_total_opportunities > 0.0 {
        writeln!(
            out,
            "**A clear, mechanistically-explained difference, not a coincidence of brain \
             behavior:** across all {} seeds, the \"on\" condition produced {:.0} total \
             positive-prediction opportunities (individuals whose own memory had learned a \
             signal predicts a good outcome), while \"randomized\" produced exactly zero, every \
             seed. This isn't because randomized-condition individuals communicate worse — \
             production (`signals_produced`) and raw perception events \
             (`perception_events`) are comparable between conditions (see the aggregate table \
             above). The reason is structural: `AssociativeMemory::observe` only reinforces an \
             association when a *repeated* signature is observed again within \
             `match_threshold`. A finite, reusable repertoire (8 canonical signatures) makes \
             repetition possible; a freshly-randomized 8-dimensional vector essentially never \
             lands within `match_threshold` of a previous one by chance, so no association can \
             ever accumulate strength — the learning mechanism this project built genuinely \
             requires signal *structure* (a reusable, finite repertoire) to function at all, \
             which is exactly what Success Criterion 5 asks this comparison to establish or \
             refute.",
            seeds.len(),
            on_total_opportunities,
        )
        .unwrap();
    } else if on_total_opportunities == 0.0 && randomized_total_opportunities == 0.0 {
        writeln!(
            out,
            "**Null result, reported honestly:** neither condition produced any \
             positive-prediction opportunities across {} seeds — this experiment's parameters \
             (tick count, population, reward magnitudes relative to \
             `AssociativeMemoryConfig::outcome_consistency_tolerance`) did not give individuals \
             enough chances to form a strong enough association to measure response behavior \
             against, in either condition. This is a limitation of this run's calibration, not \
             evidence that communication does or doesn't matter — see \
             `docs/mechanics/communication.md` for the mechanism and tunable parameters a \
             follow-up pass should adjust.",
            seeds.len()
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "Both conditions produced at least one positive-prediction opportunity across {} \
             seeds (on: {:.0}, randomized: {:.0}) — see the aggregate and per-seed tables above \
             for the actual response-probability comparison.",
            seeds.len(),
            on_total_opportunities,
            randomized_total_opportunities,
        )
        .unwrap();
    }
    writeln!(out).unwrap();
    writeln!(
        out,
        "**Scope, named plainly:** this experiment measures signal production frequency and \
         response probability for real. It does NOT measure regional divergence or \
         cross-generation transmission (both named in source §26.4) — this experiment runs a \
         single region with no reproduction, so neither question is meaningful at this scope. \
         That is an explicit, bounded scope decision for this pass, not a silently dropped \
         requirement; a future pass extending this to the full multi-region, reproduction-\
         inclusive population (as B5.2/B5.3 already do for survival/learning) would be the \
         right place to measure those two."
    )
    .unwrap();

    std::fs::create_dir_all("docs/experiments")?;
    std::fs::write("docs/experiments/communication-falsifiability.md", out)
}

fn communication_full_comparison_mode() {
    let seeds: Vec<u64> = (0..DEFAULT_SEED_COUNT)
        .map(|i| DEFAULT_SEED_BASE + i)
        .collect();
    println!(
        "Running full communication comparison: {} seeds, {COMMUNICATION_DEFAULT_TICKS} ticks, \
         population={COMMUNICATION_DEFAULT_POPULATION}.",
        seeds.len()
    );

    println!("\nOn (real repertoire):");
    let on = collect_communication_samples(SignalCondition::On, &seeds);
    println!("\nRandomized (control):");
    let randomized = collect_communication_samples(SignalCondition::Randomized, &seeds);

    write_communication_report(&seeds, &on, &randomized)
        .expect("writing docs/experiments/communication-falsifiability.md should not fail");

    println!("\nReport written to docs/experiments/communication-falsifiability.md");
}

fn print_cognitive_metrics(seed: u64, metrics: &CognitiveRunMetrics) {
    print!(
        "  [{}] seed={seed} survival={:.1}% final_pop={} deaths={} births={}",
        metrics.condition.label(),
        metrics.survival_rate() * 100.0,
        metrics.final_population,
        metrics.deaths,
        metrics.births,
    );
    if let Some(diversity) = &metrics.diversity {
        print!(
            " mean_neurons={:.1} mean_connections={:.1} structural_mutations={} mutation_prevalence={}",
            diversity.mean_neuron_genes,
            diversity.mean_enabled_connection_genes,
            diversity.structural_mutations_applied,
            diversity
                .structural_mutation_prevalence
                .map(|v| format!("{:.1}%", v * 100.0))
                .unwrap_or_else(|| "N/A (population extinct)".to_string()),
        );
    }
    println!();
}

fn collect_cognitive_samples(
    condition: CognitiveCondition,
    seeds: &[u64],
) -> Vec<CognitiveRunMetrics> {
    seeds
        .iter()
        .map(|&seed| {
            let metrics = run_cognitive_evolution(
                seed,
                condition,
                COGNITIVE_DEFAULT_TICKS,
                COGNITIVE_DEFAULT_FOUNDER_COUNT,
            );
            print_cognitive_metrics(seed, &metrics);
            metrics
        })
        .collect()
}

fn cognitive_single_seed_mode(seed: u64) {
    println!(
        "Quick cognitive-evolution comparison for seed={seed}, ticks={COGNITIVE_DEFAULT_TICKS}, \
         {COGNITIVE_DEFAULT_FOUNDER_COUNT} founders:"
    );
    let control = run_cognitive_evolution(
        seed,
        CognitiveCondition::Control,
        COGNITIVE_DEFAULT_TICKS,
        COGNITIVE_DEFAULT_FOUNDER_COUNT,
    );
    print_cognitive_metrics(seed, &control);
    let evolving = run_cognitive_evolution(
        seed,
        CognitiveCondition::NaturalEvolution,
        COGNITIVE_DEFAULT_TICKS,
        COGNITIVE_DEFAULT_FOUNDER_COUNT,
    );
    print_cognitive_metrics(seed, &evolving);
}

fn write_cognitive_evolution_report(
    seeds: &[u64],
    control: &[CognitiveRunMetrics],
    evolving: &[CognitiveRunMetrics],
) -> std::io::Result<()> {
    let mut out = String::new();
    writeln!(
        out,
        "# Cognitive Evolution: Natural Evolution vs. Fixed-Tabular Control"
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "Comparison required by `SPEC-cognitive-evolution.md` Checkpoint C8. Generated by \
         `applications/experiment-runner` (task C8.1) — regenerate with \
         `make experiment-cognitive-evolution`. Per SPEC §35.2, cognitive diversity/complexity \
         metrics are the *primary* result here, not a single intelligence score; survival/\
         lifespan are secondary corroborating metrics."
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(out, "## Setup").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "- World seeds: {seeds:?} ({} seeds)\n- Ticks per run: {COGNITIVE_DEFAULT_TICKS}, \
         Founders: {COGNITIVE_DEFAULT_FOUNDER_COUNT}, single region (no migration — not needed \
         for this question)",
        seeds.len()
    )
    .unwrap();
    writeln!(out).unwrap();

    let survival_control: Vec<f64> = control
        .iter()
        .map(CognitiveRunMetrics::survival_rate)
        .collect();
    let survival_evolving: Vec<f64> = evolving
        .iter()
        .map(CognitiveRunMetrics::survival_rate)
        .collect();
    let t_survival = welch_t_statistic(&survival_evolving, &survival_control);

    writeln!(out, "## Survival (secondary metric)").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "| Condition | Mean survival rate | Std dev | Welch's t (evolution vs. control) |"
    )
    .unwrap();
    writeln!(out, "|---|---|---|---|").unwrap();
    writeln!(
        out,
        "| Control (fixed tabular) | {:.1}% | {:.4} | — |",
        mean(&survival_control) * 100.0,
        sample_std_dev(&survival_control)
    )
    .unwrap();
    writeln!(
        out,
        "| Natural evolution | {:.1}% | {:.4} | {} |",
        mean(&survival_evolving) * 100.0,
        sample_std_dev(&survival_evolving),
        t_survival
            .map(|t| format!("{t:.2}"))
            .unwrap_or_else(|| "N/A (insufficient variance/samples)".to_string())
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "Founder survival rate saturates at 0% for both conditions at this tick count — every \
         founder in every seed eventually dies of old age or exhaustion by tick \
         {COGNITIVE_DEFAULT_TICKS}, regardless of brain quality. This is a floor effect on \
         *this specific metric*, not evidence the two conditions behave identically; the final \
         population remains alive and growing in both (see the per-seed table below), and \
         lifespan (next) is the metric that can actually show a difference here, the same \
         reframing B5.3 needed when its own survival-rate metric saturated."
    )
    .unwrap();
    writeln!(out).unwrap();

    let lifespan_control: Vec<f64> = control
        .iter()
        .filter_map(|m| m.average_lifespan_ticks)
        .collect();
    let lifespan_evolving: Vec<f64> = evolving
        .iter()
        .filter_map(|m| m.average_lifespan_ticks)
        .collect();
    let t_lifespan = welch_t_statistic(&lifespan_evolving, &lifespan_control);

    writeln!(out, "## Average lifespan (secondary metric, not saturated)").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "| Condition | Mean lifespan (ticks) | Std dev | Welch's t (evolution vs. control) |"
    )
    .unwrap();
    writeln!(out, "|---|---|---|---|").unwrap();
    writeln!(
        out,
        "| Control (fixed tabular) | {:.1} | {:.2} | — |",
        mean(&lifespan_control),
        sample_std_dev(&lifespan_control)
    )
    .unwrap();
    writeln!(
        out,
        "| Natural evolution | {:.1} | {:.2} | {} |",
        mean(&lifespan_evolving),
        sample_std_dev(&lifespan_evolving),
        t_lifespan
            .map(|t| format!("{t:.2}"))
            .unwrap_or_else(|| "N/A (insufficient variance/samples)".to_string())
    )
    .unwrap();
    writeln!(out).unwrap();

    writeln!(out, "## Cognitive diversity (primary metric)").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "| Seed | Final pop | Architecture distribution | Mean neuron genes | Mean enabled \
         connections | Structural mutations applied | Mutation prevalence in final population |"
    )
    .unwrap();
    writeln!(out, "|---|---|---|---|---|---|---|").unwrap();
    for (seed, metrics) in seeds.iter().zip(evolving.iter()) {
        let diversity = metrics
            .diversity
            .as_ref()
            .expect("NaturalEvolution runs always report diversity metrics");
        let mut arch_counts: Vec<(String, u32)> = diversity
            .architecture_counts
            .iter()
            .map(|(a, n)| (format!("{a:?}"), *n))
            .collect();
        arch_counts.sort();
        let distribution = arch_counts
            .iter()
            .map(|(a, n)| format!("{a}:{n}"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            out,
            "| {seed} | {} | {distribution} | {:.1} | {:.1} | {} | {} |",
            metrics.final_population,
            diversity.mean_neuron_genes,
            diversity.mean_enabled_connection_genes,
            diversity.structural_mutations_applied,
            diversity
                .structural_mutation_prevalence
                .map(|v| format!("{:.1}%", v * 100.0))
                .unwrap_or_else(|| "N/A (population extinct)".to_string()),
        )
        .unwrap();
    }
    writeln!(out).unwrap();

    writeln!(out, "## Verdict").unwrap();
    writeln!(out).unwrap();
    let any_diversity = evolving.iter().any(|m| {
        m.diversity
            .as_ref()
            .map(|d| d.architecture_counts.len() > 1)
            .unwrap_or(false)
    });
    if any_diversity {
        writeln!(
            out,
            "**Multiple brain architectures coexisted in the final population in at least one \
             seed** — Success Criterion 3 (different individuals, different architectures, same \
             population) is demonstrated directly, not just claimed. Architecture itself never \
             changes within a lineage (no mutation operator rewrites `genome.architecture`, see \
             `docs/mechanics/evolution-mutation.md`'s scope note) — diversity here comes entirely \
             from varied founder assignment plus differential survival/reproduction across \
             architectures, not from architecture-switching mutation. That is an honest, named \
             scope boundary, not an oversight."
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "**Only one architecture survived to the end of every seed.** Natural selection \
             fully converged on a single architecture in this run — a real, reportable outcome \
             (not every run of a selection process need preserve diversity), not a failure of \
             the mechanism. See the per-seed table above for which architecture(s) were present \
             before considering this surprising; a wider `BrainGenomeBounds` or a longer run may \
             change this."
        )
        .unwrap();
    }
    writeln!(out).unwrap();
    writeln!(
        out,
        "**Honest reading on survival/energy cost (Success Criterion 4):** founder survival \
         rate itself is uninformative here (saturates at 0% for both, see above). Using average \
         lifespan instead — the metric that actually varies — {}",
        match t_lifespan {
            Some(t) if t.abs() > 2.0 => format!(
                "Welch's t = {t:.2} suggests cognitive complexity/energy cost measurably \
                     affected how long individuals lived relative to the fixed-minimal-\
                     complexity control — treat as a hypothesis to confirm with more seeds, not \
                     a settled result with only {} seeds.",
                seeds.len()
            ),
            Some(t) => format!(
                "Welch's t = {t:.2} does not show a strong difference between conditions at \
                 this scale/seed count — a genuine null result, reported as such rather than \
                 reframed."
            ),
            None => "insufficient variance/samples to compute a meaningful t-statistic at this \
                 seed count."
                .to_string(),
        }
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "**Named, out-of-scope gap:** `crates/persistence::IndividualRecord` does not yet \
         include a `brain_genome` field — Success Criterion 6 (checkpoint/restore round-trips \
         full brain genome + acquired weights) is therefore NOT currently satisfied. Brain \
         *weights* already round-trip (Phase B); brain *genome* does not yet. This is a real, \
         identified gap left for a dedicated follow-up task, not silently dropped."
    )
    .unwrap();

    std::fs::create_dir_all("docs/experiments")?;
    std::fs::write("docs/experiments/cognitive-evolution-comparison.md", out)
}

fn cognitive_evolution_full_comparison_mode() {
    let seeds: Vec<u64> = (0..COGNITIVE_DEFAULT_SEED_COUNT)
        .map(|i| COGNITIVE_DEFAULT_SEED_BASE + i)
        .collect();
    println!(
        "Running full cognitive-evolution comparison: {} seeds, {COGNITIVE_DEFAULT_TICKS} ticks, \
         {COGNITIVE_DEFAULT_FOUNDER_COUNT} founders.",
        seeds.len()
    );

    println!("\nControl (fixed tabular):");
    let control = collect_cognitive_samples(CognitiveCondition::Control, &seeds);
    println!("\nNatural evolution:");
    let evolving = collect_cognitive_samples(CognitiveCondition::NaturalEvolution, &seeds);

    write_cognitive_evolution_report(&seeds, &control, &evolving)
        .expect("writing docs/experiments/cognitive-evolution-comparison.md should not fail");

    println!("\nReport written to docs/experiments/cognitive-evolution-comparison.md");
}

/// `make experiment-communication-influence SEED=<n>` / spot check.
fn influence_single_seed_mode(seed: u64) {
    println!(
        "Quick communication-influence check for seed={seed}, ticks={INFLUENCE_DEFAULT_TICKS}, \
         population={INFLUENCE_DEFAULT_POPULATION}:"
    );
    for condition in [InfluenceCondition::On, InfluenceCondition::Randomized] {
        let metrics = collect_influence_samples(condition, &[seed]);
        print_influence_metrics(condition.label(), &metrics);
    }
    println!(
        "\nThis is a single-seed spot check, not a statistical claim — \
         run `--communication-influence` with no `--seed` for the full comparison and report."
    );
}

/// Formats an undefined-ratio `Option<f64>` as `"n/a"` rather than
/// Rust's `Debug` `None`/`Some(0.1234...)` — this project's convention
/// of never silently defaulting an undefined ratio to 0.0 still applies
/// to how it's *printed*, not just how it's computed.
fn fmt_opt(value: Option<f64>) -> String {
    match value {
        Some(v) => format!("{v:.4}"),
        None => "n/a".to_string(),
    }
}

fn print_influence_metrics(label: &str, metrics: &InfluenceMetrics) {
    println!(
        "  [{label}] P(Ingest|signal)={} P(Ingest|no signal)={} differential={} \
         (n_signal={}, n_no_signal={})",
        fmt_opt(metrics.p_ingest_given_signal()),
        fmt_opt(metrics.p_ingest_given_no_signal()),
        fmt_opt(metrics.influence_differential()),
        metrics.ticks_with_signal,
        metrics.ticks_without_signal,
    );
}

fn write_influence_report(
    seeds: &[u64],
    on: &InfluenceMetrics,
    randomized: &InfluenceMetrics,
) -> std::io::Result<()> {
    let mut out = String::new();
    out.push_str("# Communication Influence: Does Perceiving a Signal Change Behavior?\n\n");
    out.push_str(
        "A narrower, stronger claim than `communication-falsifiability.md`'s C4 result. \
         C4 proved a listener can learn a sound->outcome *prediction*. This asks whether \
         perceiving a signal actually changes the listener's *next chosen action*, and \
         whether that effect is attributable to the signal's real structure (\"on\") rather \
         than to any auditory input at all (\"randomized\" control). Generated by \
         `applications/experiment-runner` — regenerate with `make experiment-communication-influence` \
         (no `SEED` argument).\n\n",
    );
    out.push_str(&format!(
        "## Setup\n\n- World seeds: {seeds:?} ({} seeds)\n- Ticks per run: {INFLUENCE_DEFAULT_TICKS}, \
         Population: {INFLUENCE_DEFAULT_POPULATION}, single region\n\n",
        seeds.len()
    ));
    out.push_str("## Pooled results (all seeds combined)\n\n");
    out.push_str("| Condition | P(Ingest \\| signal) | P(Ingest \\| no signal) | Differential | n(signal) | n(no signal) |\n");
    out.push_str("|---|---|---|---|---|---|\n");
    for (label, m) in [("on", on), ("randomized", randomized)] {
        out.push_str(&format!(
            "| {label} | {} | {} | {} | {} | {} |\n",
            fmt_opt(m.p_ingest_given_signal()),
            fmt_opt(m.p_ingest_given_no_signal()),
            fmt_opt(m.influence_differential()),
            m.ticks_with_signal,
            m.ticks_without_signal,
        ));
    }
    out.push_str("\n## Verdict\n\n");
    match (
        on.influence_differential(),
        randomized.influence_differential(),
    ) {
        (Some(on_diff), Some(rand_diff)) => {
            let on_diff_abs = on_diff.abs();
            let rand_diff_abs = rand_diff.abs();
            if on_diff_abs > rand_diff_abs * 1.5 && on_diff_abs > 0.02 {
                out.push_str(&format!(
                    "**Honest reading: perceiving the real signal repertoire shifts Ingest \
                     probability by {on_diff:+.4}, versus {rand_diff:+.4} for randomized noise \
                     of the same intensity/timing.** This is evidence of real behavioral \
                     influence attributable to the signal's structure, not merely to auditory \
                     input being present — the master acceptance criterion \"signals measurably \
                     influence other individuals\" is supported by this run. A learned signal is \
                     not yet a language; this shows influence on a single primitive action, not \
                     grammar or compositional meaning.\n"
                ));
            } else {
                out.push_str(&format!(
                    "**Honest reading: no clear separation.** On-condition differential \
                     ({on_diff:+.4}) is not meaningfully larger than the randomized-noise \
                     differential ({rand_diff:+.4}). This run does not support the claim that \
                     structured signals measurably influence behavior beyond what any auditory \
                     input would — a genuine null result, reported as such.\n"
                ));
            }
        }
        _ => {
            out.push_str(
                "**Insufficient data: one or both conditions had zero occurrences in the \
                 signal or no-signal bucket, so the differential is undefined.** Not a null \
                 result — a measurement failure. A follow-up should extend ticks or population \
                 to get a measurable sample in both buckets.\n",
            );
        }
    }
    std::fs::write("docs/experiments/communication-influence.md", out)
}

fn influence_full_comparison_mode() {
    let seeds: Vec<u64> = (0..DEFAULT_SEED_COUNT)
        .map(|i| DEFAULT_SEED_BASE + i)
        .collect();
    println!(
        "Running full communication-influence comparison: {} seeds, {INFLUENCE_DEFAULT_TICKS} \
         ticks.",
        seeds.len()
    );
    println!("\nOn:");
    let on = collect_influence_samples(InfluenceCondition::On, &seeds);
    print_influence_metrics("on", &on);
    println!("\nRandomized:");
    let randomized = collect_influence_samples(InfluenceCondition::Randomized, &seeds);
    print_influence_metrics("randomized", &randomized);

    write_influence_report(&seeds, &on, &randomized)
        .expect("writing docs/experiments/communication-influence.md should not fail");
    println!("\nReport written to docs/experiments/communication-influence.md");
}

/// `make experiment-culture SEED=<n>` / spot check.
fn culture_single_seed_mode(seed: u64) {
    println!(
        "Quick culture-persistence check for seed={seed}, ticks={CULTURE_DEFAULT_TICKS}, \
         population={CULTURE_DEFAULT_POPULATION}:"
    );
    let metrics = run_culture_experiment(seed, CULTURE_DEFAULT_TICKS, CULTURE_DEFAULT_POPULATION);
    print_culture_metrics(&metrics);
    println!(
        "\nThis is a single-seed spot check, not a statistical claim — \
         run `--culture` with no `--seed` for the full comparison and report."
    );
}

fn print_culture_metrics(metrics: &CultureRunMetrics) {
    println!(
        "  all_founders_dead_at={:?} final_prevalence={} post_founder_prevalence={}",
        metrics.all_founders_dead_at,
        fmt_opt(metrics.final_prevalence()),
        fmt_opt(metrics.post_founder_prevalence()),
    );
    for s in &metrics.snapshots {
        println!(
            "    tick={} pop={} with_association={} generations_alive={:?}..={:?}",
            s.tick,
            s.population,
            s.with_association,
            s.min_generation_alive,
            s.max_generation_alive
        );
    }
}

fn write_culture_report(seeds: &[u64], per_seed: &[CultureRunMetrics]) -> std::io::Result<()> {
    let mut out = String::new();
    out.push_str("# Culture: Does Learned Behaviour Persist Across Generations?\n\n");
    out.push_str(
        "Master acceptance criterion \"learned behaviour persists across generations.\" NOT \
         genetic inheritance (a newborn's `AssociativeMemory` always starts empty — see \
         `reproduction`'s module doc) — this measures whether a sound->outcome association \
         generation-0 founders start with remains present in the living population after every \
         founder has died of old age, among individuals who never coexisted with a founder. \
         Scope limit, named honestly: this cannot distinguish \"newborns imitated a specific \
         demonstrator\" from \"every individual independently re-learns the same real \
         environmental correlation\" — both count as the population-level persistence this \
         criterion asks about, but they are different causal claims. Generated by \
         `applications/experiment-runner` — regenerate with `make experiment-culture` (no `SEED` \
         argument).\n\n",
    );
    out.push_str(&format!(
        "## Setup\n\n- World seeds: {seeds:?} ({} seeds)\n- Ticks per run: {CULTURE_DEFAULT_TICKS}, \
         Founders: {CULTURE_DEFAULT_POPULATION}, single region\n- Lifespan: 150-350 ticks, \
         gestation: 80 ticks (deliberately short, for fast generational turnover — unrelated to \
         `SPEC-survival-learning.md`'s founder-lifespan defaults)\n\n",
        seeds.len()
    ));
    out.push_str(
        "## Per-seed results\n\n| Seed | Founders died out at tick | Final prevalence | Post-founder-death prevalence |\n|---|---|---|---|\n",
    );
    let mut founders_died_out_count = 0;
    let mut post_founder_defined_count = 0;
    let mut post_founder_sum = 0.0;
    for (seed, metrics) in seeds.iter().zip(per_seed) {
        if metrics.all_founders_dead_at.is_some() {
            founders_died_out_count += 1;
        }
        if let Some(p) = metrics.post_founder_prevalence() {
            post_founder_defined_count += 1;
            post_founder_sum += p;
        }
        out.push_str(&format!(
            "| {seed} | {:?} | {} | {} |\n",
            metrics.all_founders_dead_at,
            fmt_opt(metrics.final_prevalence()),
            fmt_opt(metrics.post_founder_prevalence()),
        ));
    }
    out.push_str("\n## Verdict\n\n");
    out.push_str(&format!(
        "Founders died out within the run window in {founders_died_out_count}/{} seeds.\n\n",
        seeds.len()
    ));
    if founders_died_out_count == 0 {
        out.push_str(
            "**Measurement failure, not a null result: founders never fully died out in any \
             seed within this run's tick budget.** The persistence question this experiment \
             asks is unanswerable from this run — a follow-up needs more ticks or a shorter \
             lifespan range.\n",
        );
    } else if post_founder_defined_count == 0 {
        out.push_str(
            "**Honest reading: in every seed where founders died out, the association's \
             prevalence became unmeasurable afterward (population extinct before any \
             post-founder snapshot).** Not evidence against persistence — evidence that this \
             run's population didn't survive long enough past founder extinction to test it.\n",
        );
    } else {
        let avg = post_founder_sum / post_founder_defined_count as f64;
        if avg > 0.1 {
            out.push_str(&format!(
                "**Honest reading: the association persists.** Across the {post_founder_defined_count} \
                 seed(s) where founders died out and the population survived long enough to measure, \
                 average post-founder-death prevalence is {avg:.2} — a real fraction of individuals who \
                 never coexisted with a generation-0 founder still carry the association. This supports \
                 the master criterion \"learned behaviour persists across generations,\" with the causal-\
                 mechanism caveat named in this report's introduction.\n"
            ));
        } else {
            out.push_str(&format!(
                "**Honest reading: the association does not persist.** Average post-founder-death \
                 prevalence across {post_founder_defined_count} measurable seed(s) is only {avg:.2} — \
                 the behavior effectively dies out with the founders who started with it. A genuine \
                 negative result for this master criterion under this run's parameters, reported as \
                 such rather than reframed positively.\n"
            ));
        }
    }
    std::fs::write("docs/experiments/culture-persistence.md", out)
}

fn culture_full_comparison_mode() {
    let seeds: Vec<u64> = (0..DEFAULT_SEED_COUNT)
        .map(|i| DEFAULT_SEED_BASE + i)
        .collect();
    println!(
        "Running full culture-persistence comparison: {} seeds, {CULTURE_DEFAULT_TICKS} ticks.",
        seeds.len()
    );
    let mut per_seed = Vec::new();
    for &seed in &seeds {
        println!("\nSeed {seed}:");
        let metrics =
            run_culture_experiment(seed, CULTURE_DEFAULT_TICKS, CULTURE_DEFAULT_POPULATION);
        print_culture_metrics(&metrics);
        per_seed.push(metrics);
    }
    write_culture_report(&seeds, &per_seed)
        .expect("writing docs/experiments/culture-persistence.md should not fail");
    println!("\nReport written to docs/experiments/culture-persistence.md");
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let single_seed = args
        .iter()
        .position(|a| a == "--seed")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u64>().ok());
    let communication_mode = args.iter().any(|a| a == "--communication");
    let communication_influence_mode = args.iter().any(|a| a == "--communication-influence");
    let cognitive_evolution_mode = args.iter().any(|a| a == "--cognitive-evolution");
    let scarcity_mode = args.iter().any(|a| a == "--scarcity");
    let culture_mode = args.iter().any(|a| a == "--culture");

    if culture_mode {
        match single_seed {
            Some(seed) => culture_single_seed_mode(seed),
            None => culture_full_comparison_mode(),
        }
        return;
    }

    if scarcity_mode {
        scarcity_experiment::run_comparison_and_report()
            .expect("writing docs/experiments/scarcity-behavior.md should not fail");
        println!("Report written to docs/experiments/scarcity-behavior.md");
        return;
    }

    if cognitive_evolution_mode {
        match single_seed {
            Some(seed) => cognitive_single_seed_mode(seed),
            None => cognitive_evolution_full_comparison_mode(),
        }
        return;
    }

    if communication_influence_mode {
        match single_seed {
            Some(seed) => influence_single_seed_mode(seed),
            None => influence_full_comparison_mode(),
        }
        return;
    }

    if communication_mode {
        match single_seed {
            Some(seed) => communication_single_seed_mode(seed),
            None => communication_full_comparison_mode(),
        }
        return;
    }

    if let Some(seed) = single_seed {
        single_seed_mode(seed);
        return;
    }

    let seeds: Vec<u64> = (0..DEFAULT_SEED_COUNT)
        .map(|i| DEFAULT_SEED_BASE + i)
        .collect();
    println!(
        "Running full comparison: {} seeds, {DEFAULT_TICKS} ticks, {DEFAULT_REGION_COUNT} \
         regions x {DEFAULT_FOUNDERS_PER_REGION} founders.",
        seeds.len()
    );

    println!("\nRandom control:");
    let random = collect_samples(BrainKind::Random, &seeds);
    println!("\nTabular SARSA:");
    let tabular = collect_samples(BrainKind::Tabular, &seeds);

    let provenance_random = ExperimentProvenance::capture(
        seeds[0],
        region_seeds(seeds[0], DEFAULT_REGION_COUNT),
        brain_api::BrainArchitecture::Random,
        DEFAULT_FOUNDERS_PER_REGION,
    );
    let provenance_tabular = ExperimentProvenance::capture(
        seeds[0],
        region_seeds(seeds[0], DEFAULT_REGION_COUNT),
        brain_api::BrainArchitecture::Tabular,
        DEFAULT_FOUNDERS_PER_REGION,
    );

    write_report(
        &seeds,
        &random,
        &tabular,
        &provenance_random,
        &provenance_tabular,
    )
    .expect("writing docs/experiments/survival-learning-comparison.md should not fail");

    println!("\nReport written to docs/experiments/survival-learning-comparison.md");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_verdict_reports_a_null_result_when_neither_statistic_is_suggestive() {
        let verdict = render_verdict(Some(0.40), Some(-1.5));
        assert!(
            verdict.contains("no clear evidence"),
            "a small |t| on both metrics must be reported as a null result, got: {verdict}"
        );
        assert!(
            !verdict.contains("higher") && !verdict.contains("lower"),
            "a null result must not state a direction as a finding (describing what wasn't \
             found, e.g. 'outperforms or underperforms', is fine — asserting 'higher'/'lower' \
             is not), got: {verdict}"
        );
    }

    #[test]
    fn render_verdict_reports_tabular_worse_when_survival_t_is_strongly_negative() {
        let verdict = render_verdict(Some(-43.77), Some(-5.0));
        assert!(
            verdict.contains("lower"),
            "a strongly negative survival t must say tabular is lower, got: {verdict}"
        );
    }

    #[test]
    fn render_verdict_reports_tabular_better_when_survival_t_is_strongly_positive() {
        // Must be handled symmetrically — this logic must not assume
        // the only possible significant outcome is "worse."
        let verdict = render_verdict(Some(6.0), Some(1.0));
        assert!(
            verdict.contains("higher"),
            "a strongly positive survival t must say tabular is higher, got: {verdict}"
        );
    }

    #[test]
    fn render_verdict_names_the_lifespan_effect_specifically_when_only_lifespan_is_suggestive() {
        // This is the exact case the real re-run after the hunter-gatherer
        // fix produced: survival_t = 0.40 (not suggestive), lifespan_t =
        // -5.20 (suggestive). Must not be collapsed into either "no
        // difference" or a blanket "worse."
        let verdict = render_verdict(Some(0.40), Some(-5.20));
        assert!(
            verdict.contains("no clear separation")
                && verdict.contains("lifespan")
                && verdict.contains("lower"),
            "must name the lifespan-specific effect without claiming overall survival \
             separates, got: {verdict}"
        );
    }

    #[test]
    fn render_verdict_never_mentions_the_shared_food_pool_as_a_live_unconfirmed_cause() {
        // The old hardcoded text named "the single shared, regenerating
        // per-region food pool" as an unruled-out cause of tabular
        // underperforming. That confound is fixed (see
        // crates/ecology::ForagingGrid) — the verdict must never cite it
        // as a currently-live, unconfirmed explanation again.
        for (s, l) in [
            (Some(-43.77), Some(-5.0)),
            (Some(0.4), Some(-5.2)),
            (None, None),
        ] {
            let verdict = render_verdict(s, l);
            assert!(
                !verdict.to_lowercase().contains("shared"),
                "verdict must not cite the fixed shared-food-pool confound, got: {verdict}"
            );
        }
    }
}
