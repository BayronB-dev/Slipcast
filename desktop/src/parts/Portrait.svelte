<script lang="ts">
  import type { Face } from "../lib/scene";

  interface Props {
    who: "pc" | "celular";
    face: Face;
    size?: number;
  }
  /** Una figura entera, pequeña y quieta. Es de adorno: lo que cuenta su cara lo dice el texto de al lado. */
  let { who, face, size = 60 }: Props = $props();
</script>

{#key `${who}-${face}`}
  <img class={who} src="/personajes/{who}-{face}-chica.webp" alt="" draggable="false" style:--lado="{size}px" />
{/key}

<style>
  img {
    display: block;
    flex: none;
    width: var(--lado);
    height: var(--lado);
    -webkit-user-drag: none;
    /* Al cambiar de cara da un pequeño salto, como si reaccionara. */
    animation: react 380ms cubic-bezier(0.34, 1.7, 0.5, 1);
    transform-origin: 50% 94%;
  }
  /* El celular es estrecho y su imagen, cuadrada: sin recortar el aire quedaría lejos del texto. */
  .celular { width: calc(var(--lado) * 0.68); object-fit: cover; }
  /* La imagen trae su sombra, pero es clara: de noche no se ve y hace falta otra. */
  @media (prefers-color-scheme: dark) {
    img { filter: drop-shadow(2px 4px 4px var(--sombreado)); }
  }
  @keyframes react { from { transform: scale(1.08, 0.86); } }
</style>
