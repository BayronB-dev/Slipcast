<script lang="ts">
  import type { Snippet } from "svelte";
  import type { Face } from "../lib/scene";
  import Portrait from "./Portrait.svelte";

  interface Props {
    who: "pc" | "celular";
    face: Face;
    title: string;
    help?: string;
    /** Un lector de pantalla lo dice enseguida, aunque esté leyendo otra cosa. */
    urgent?: boolean;
    /** `help` cuenta cuánto va. Un lector de pantalla lo dice al salir el aviso; a cada paso no dejaría oír nada más. */
    counting?: boolean;
    actions?: Snippet;
  }
  let { who, face, title, help, urgent = false, counting = false, actions }: Props = $props();
</script>

<div class="notice panel" role={urgent ? "alert" : "status"}>
  <Portrait {who} {face} />
  <div class="text">
    <p class="title">{title}</p>
    {#if help}<p class="nota" aria-live={counting ? "off" : undefined}>{help}</p>{/if}
  </div>
  {#if actions}<div class="buttons">{@render actions()}</div>{/if}
</div>

<style>
  .notice {
    display: flex;
    align-items: center;
    gap: var(--e3);
    min-height: 68px;
    padding: var(--e1) var(--e3) var(--e1) var(--e4);
  }
  /* Con varias líneas, que no toquen el borde del panel. */
  .text { flex: 1; min-width: 0; padding: var(--e1) 0; overflow-wrap: anywhere; }
  .title { font-weight: 560; }
  .buttons { flex: none; display: flex; align-items: center; gap: var(--e2); }
  /* Si es estrecho, los botones que no quepan al lado del texto van debajo. El texto sigue junto a la figura. */
  @container (max-width: 640px) {
    .notice { flex-wrap: wrap; }
    .text { flex-basis: auto; max-width: calc(100% - 72px); }
    .buttons { flex: 0 1 auto; flex-wrap: wrap; justify-content: end; margin-left: auto; }
  }
  /* En el visor más estrecho la figura se llevaría una línea entera, encima de la imagen. */
  @container (max-width: 280px) {
    .notice { padding-left: var(--e3); }
    .notice > :global(img) { display: none; }
    .text { max-width: none; }
  }
</style>
