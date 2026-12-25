<!--
  三态开关：全部启用 / 部分启用 / 全部禁用
  原生 button[role=switch]，支持键盘 Enter/Space（浏览器原生）
-->
<script setup lang="ts">
import { computed } from "vue";

const props = defineProps<{
  checked: boolean;
  indeterminate?: boolean;
  disabled?: boolean;
  ariaLabel?: string;
}>();

const emit = defineEmits<{ change: [next: boolean] }>();

const ariaChecked = computed(() => {
  if (props.indeterminate) return "mixed";
  return props.checked ? "true" : "false";
});

function onClick() {
  if (props.disabled) return;
  // 未全开（含部分启用）→ 全开；全开 → 全关
  emit("change", !props.checked);
}
</script>

<template>
  <button
    type="button"
    role="switch"
    class="tri-switch"
    :class="{
      'is-checked': checked && !indeterminate,
      'is-indeterminate': indeterminate,
      'is-disabled': disabled,
    }"
    :aria-checked="ariaChecked"
    :aria-label="ariaLabel"
    :disabled="disabled"
    @click.stop="onClick"
    @keydown.stop
  >
    <span class="tri-switch__thumb"></span>
  </button>
</template>

<style scoped>
.tri-switch {
  position: relative;
  width: 36px;
  height: 20px;
  padding: 0;
  border: none;
  border-radius: 10px;
  background: #d2d2d7;
  cursor: pointer;
  transition: background 0.2s ease;
  flex-shrink: 0;
}

.tri-switch__thumb {
  position: absolute;
  top: 2px;
  left: 2px;
  width: 16px;
  height: 16px;
  border-radius: 50%;
  background: #fff;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.25);
  transition: transform 0.2s ease, background 0.2s ease;
  display: flex;
  align-items: center;
  justify-content: center;
}

.tri-switch.is-checked {
  background: #34c759;
}

.tri-switch.is-checked .tri-switch__thumb {
  transform: translateX(16px);
}

.tri-switch.is-indeterminate {
  background: #ffb020;
}

.tri-switch.is-indeterminate .tri-switch__thumb {
  transform: translateX(8px);
}

/* 部分启用：滑块内显示短横 */
.tri-switch.is-indeterminate .tri-switch__thumb::after {
  content: "";
  width: 8px;
  height: 2px;
  border-radius: 1px;
  background: #b26a00;
}

.tri-switch.is-disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.tri-switch:focus-visible {
  outline: 2px solid #0071e3;
  outline-offset: 2px;
}
</style>
