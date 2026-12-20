<script setup lang="ts">
import { computed } from 'vue'
import { VeyAlert, VeyButton, VeyCheckbox, VeyFormItem, VeyInput } from '@veydeck/vue'
import type { RunLimits } from '../api'
import { t } from '../suite'

defineProps<{
  section: string
  launching: boolean
  limits: RunLimits
  busy: boolean
}>()
const emit = defineEmits<{ close: []; start: [] }>()

const timeoutMs = defineModel<number | null>('timeoutMs', { required: true })
const skipTlsVerification = defineModel<boolean>('skipTlsVerification', { required: true })
const options = defineModel<Record<keyof RunLimits, number | null>>('options', { required: true })

const runFields = computed(
  () =>
    [
      { key: 'concurrency', label: t('配置并发用户', 'Configured users') },
      { key: 'durationSecs', label: t('运行时长（秒）', 'Duration (s)') },
      { key: 'rpsLimit', label: t('全局 RPS 上限', 'Global RPS limit') },
    ] as const,
)

/** 更新当前会话的压测参数草稿。 */
function setRunOption(key: keyof RunLimits, value: string | number | null) {
  options.value = { ...options.value, [key]: value === null ? null : Number(value) }
}
</script>

<template>
  <div data-ui="execution-settings" class="settings-body">
    <section
      v-if="!launching && section === 'request'"
      data-slot="request-settings"
      class="settings-section"
    >
      <p class="settings-hint">
        {{
          t(
            '设置作用于当前请求草稿，保存请求后会随模板保留。',
            'These settings apply to the current draft and are stored when you save the request.',
          )
        }}
      </p>
      <VeyFormItem :label="t('超时时间（毫秒）', 'Timeout (ms)')" for="http-test-timeout">
        <VeyInput
          id="http-test-timeout"
          v-model="timeoutMs"
          type="number"
          :min="100"
          :max="60000"
          :step="1"
        />
      </VeyFormItem>
      <VeyCheckbox v-model="skipTlsVerification">
        {{ t('跳过 TLS 证书校验', 'Skip TLS certificate verification') }}
      </VeyCheckbox>
      <VeyAlert v-if="skipTlsVerification" type="warning">
        {{
          t(
            '仅用于你信任的测试服务。此设置同时用于该请求的压测。',
            'Use only with test services you trust. Load tests for this request use the same setting.',
          )
        }}
      </VeyAlert>
    </section>

    <section v-else data-slot="load-test-settings" class="settings-section">
      <VeyFormItem
        v-for="field in runFields"
        :key="field.key"
        :label="field.label"
        :for="'run-' + field.key"
        required
      >
        <VeyInput
          :id="'run-' + field.key"
          :model-value="options[field.key]"
          type="number"
          :min="1"
          :max="limits[field.key]"
          :step="1"
          @update:model-value="setRunOption(field.key, $event)"
          @keydown.enter.prevent="launching && emit('start')"
        />
      </VeyFormItem>
    </section>

    <div v-if="launching" class="actions settings-actions">
      <VeyButton @click="emit('close')">{{ t('返回目标', 'Back to target') }}</VeyButton>
      <VeyButton type="primary" :loading="busy" @click="emit('start')">
        {{ t('开始压测', 'Start load test') }}
      </VeyButton>
    </div>
  </div>
</template>
