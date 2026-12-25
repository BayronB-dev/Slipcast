<script lang="ts">
  import { icons, type IconName } from "./icons";

  let { name }: { name: IconName } = $props();
</script>

<svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true"><path d={icons[name]} /></svg>

<style>
  svg {
    flex: none;
    fill: none;
    stroke: currentColor;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-linejoin: round;
  }
</style>
