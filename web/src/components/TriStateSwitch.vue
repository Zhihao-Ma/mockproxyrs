<!--
  Copyright 2024 mazao

  Licensed under the Apache License, Version 2.0 (the "License");
  you may not use this file except in compliance with the License.
  You may obtain a copy of the License at

      http://www.apache.org/licenses/LICENSE-2.0

  Unless required by applicable law or agreed to in writing, software
  distributed under the License is distributed on an "AS IS" BASIS,
  WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
  See the License for the specific language governing permissions and
  limitations under the License.
-->

<script setup lang="ts">
/**
 * 三态开关（全部启用 / 部分启用 / 全部禁用）
 *
 * 使用原生 button[role=switch]：Enter/Space 由浏览器原生触发 click，不重复绑定 keydown。
 * 点击发射目标状态 next：当前全部启用 → false；部分启用或全部禁用 → true。
 */
const props = withDefaults(
  defineProps<{
    checked: boolean;
    indeterminate?: boolean;
    disabled?: boolean;
    ariaLabel?: string;
  }>(),
  {
    indeterminate: false,
    disabled: false,
    ariaLabel: "切换",
  },
);

const emit = defineEmits<{
  (e: "change", next: boolean): void;
}>();

function onClick() {
  if (props.disabled) return;
  emit("change", !props.checked);
}
</script>

<template>
  <button
    type="button"
    role="switch"
    class="tri-state-switch"
    :class="{
      'is-checked': checked,
      'is-indeterminate': indeterminate && !checked,
      'is-disabled': disabled,
    }"
    :aria-checked="checked ? 'true' : indeterminate ? 'mixed' : 'false'"
    :aria-label="ariaLabel"
    :disabled="disabled"
    @click="onClick"
  >
    <span class="tri-state-switch__track">
      <span class="tri-state-switch__thumb"></span>
    </span>
  </button>
</template>

<style scoped>
.tri-state-switch {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 0;
  border: none;
  background: transparent;
  cursor: pointer;
  vertical-align: middle;
  border-radius: 10px;
}

.tri-state-switch:focus-visible {
  outline: 2px solid #0071e3;
  outline-offset: 2px;
}

.tri-state-switch__track {
  position: relative;
  display: inline-block;
  width: 36px;
  height: 20px;
  border-radius: 10px;
  background: #d2d2d7;
  transition: background 0.2s ease;
}

.tri-state-switch__thumb {
  position: absolute;
  top: 2px;
  left: 2px;
  width: 16px;
  height: 16px;
  border-radius: 50%;
  background: #fff;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.25);
  transition: transform 0.2s ease, width 0.15s ease, height 0.15s ease, top 0.15s ease,
    left 0.15s ease;
}

.tri-state-switch.is-checked .tri-state-switch__track {
  background: #34c759;
}

.tri-state-switch.is-checked .tri-state-switch__thumb {
  transform: translateX(16px);
}

.tri-state-switch.is-indeterminate .tri-state-switch__track {
  background: #f5a623;
}

.tri-state-switch.is-indeterminate .tri-state-switch__thumb {
  top: 50%;
  left: 50%;
  width: 10px;
  height: 2px;
  border-radius: 1px;
  transform: translate(-50%, -50%);
  box-shadow: none;
}

.tri-state-switch.is-disabled {
  cursor: not-allowed;
  opacity: 0.5;
}
</style>
