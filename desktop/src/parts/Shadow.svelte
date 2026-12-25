<script lang="ts">
  import type { Piece } from "../lib/stage/data";
  import { place, SHADOW_MARGIN } from "../lib/stage/place";

  /** La sombra de una pieza de la escena en la pared: lavanda en claro, casi negra en oscuro. */
  let { piece, u }: { piece: Piece; u: number } = $props();
</script>

<picture>
  <source srcset="/figuras/sombra-{piece}-oscura.webp" media="(prefers-color-scheme: dark)" />
  <img src="/figuras/sombra-{piece}-clara.webp" alt="" draggable="false" decoding="sync" style={place(piece, u, 0, 0, 1, SHADOW_MARGIN)} />
</picture>
