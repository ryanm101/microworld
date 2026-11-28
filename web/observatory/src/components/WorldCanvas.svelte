<script lang="ts">
  import { renderWorldIndicator } from '../pixi/worldIndicator';

  let { lifecycle }: { lifecycle: string | null } = $props();
  let canvasEl = $state<HTMLDivElement | null>(null);

  $effect(() => {
    if (canvasEl && lifecycle) {
      renderWorldIndicator(canvasEl, lifecycle);
    }
  });
</script>

<section aria-labelledby="canvas-heading">
  <h2 id="canvas-heading">World indicator</h2>
  <!--
    Canvas pixel content is invisible to assistive technology — this view
    is purely a visual restatement of the lifecycle text already
    announced by StatusPanel's aria-live region above, so it's marked
    aria-hidden (decorative) rather than duplicated as a second live
    region, which would cause screen readers to announce every update
    twice.
  -->
  <div bind:this={canvasEl} class="world-canvas" data-testid="world-canvas" aria-hidden="true"></div>
  <p class="visually-hidden">
    {lifecycle ? `Indicator shows lifecycle state: ${lifecycle}` : 'No lifecycle data to display yet'}
  </p>
</section>

<style>
  section {
    background: var(--color-surface);
    border: 1px solid var(--color-border);
    border-radius: var(--radius);
    padding: var(--space-4);
  }

  h2 {
    margin-bottom: var(--space-3);
  }

  .world-canvas {
    display: inline-block;
  }
</style>
