<script lang="ts">
  interface Props {
    label: string;
    checked: boolean;
    onchange: (checked: boolean) => void;
    disabled?: boolean;
  }
  let { label, checked, onchange, disabled = false }: Props = $props();
</script>

<button class="interruptor" type="button" role="switch" aria-checked={checked} aria-label={label} {disabled}
  onclick={() => onchange(!checked)}><span class="arcilla"></span></button>
