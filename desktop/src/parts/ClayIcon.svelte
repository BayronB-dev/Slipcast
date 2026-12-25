<script lang="ts">
  /** Un icono de arcilla de public/iconos, con su sombra en la pared. Es de adorno: lo que hace lo dice el texto. */
  let { name, size = 56 }: { name: string; size?: number } = $props();
</script>

<img src="/iconos/{name}.webp" alt="" draggable="false" width={size} height={size} style:--lado="{size}px" />

<style>
  img {
    display: block;
    flex: none;
    -webkit-user-drag: none;
    filter: drop-shadow(calc(var(--lado) * 0.045) calc(var(--lado) * 0.085) calc(var(--lado) * 0.055) color-mix(in srgb, var(--sombra) calc(var(--fuerza-sombra) * 100%), transparent));
  }
</style>
