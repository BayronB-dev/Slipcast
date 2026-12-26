<script lang="ts">
  import type { AppRequest } from "../lib/contract";
  import { say } from "../lib/language.svelte";
  import Icon from "./Icon.svelte";

  /** El informe para contar un problema. Si no se pudo guardar, lo dice el aviso de siempre. */
  let { saved, request }: { saved: boolean; request: (request: AppRequest) => void } = $props();
</script>

<button class="accion" onclick={() => request({ t: "save_report" })}>
  <Icon name={saved ? "done" : "save"} /><span role="status">{saved ? say("Guardado", "Saved") : say("Guardar informe", "Save report")}</span></button>
