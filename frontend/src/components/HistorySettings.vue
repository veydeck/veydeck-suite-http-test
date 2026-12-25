<script setup lang="ts">
import { computed, onMounted, onScopeDispose, ref } from 'vue'
import { VeyButton, VeyCheckbox, VeyFormItem, VeyInput } from '@veydeck/vue'
import { api, type HistorySettings } from '@/api'
import { t } from '@/suite'

const emit = defineEmits<{ error: [cause: unknown] }>()
const saved = ref<HistorySettings>()
const draft = ref<HistorySettings>()
const pending = ref(false)
const confirmed = ref(false)
let disposed = false
onScopeDispose(() => {
  disposed = true
})
const fields = computed(
  () =>
    [
      { key: 'maxBodyKib', label: t('单条正文上限（KiB）', 'Body limit (KiB)'), max: 1024 },
      { key: 'maxRecords', label: t('最多保留正文（条）', 'Maximum stored bodies'), max: 5000 },
      { key: 'retentionDays', label: t('保留时间（天）', 'Retention (days)'), max: 365 },
    ] as const,
)
const invalid = computed(() =>
  fields.value.some(({ key, max }) => {
    const value = draft.value?.[key]
    return !value || !Number.isInteger(value) || value < 1 || value > max
  }),
)
const changed = computed(
  () =>
    draft.value?.enabled !== saved.value?.enabled ||
    fields.value.some(({ key }) => draft.value?.[key] !== saved.value?.[key]),
)

/** 以服务返回的实际值为基准，提交失败时保留已编辑的设置。 */
async function sync(save: boolean) {
  if (pending.value || (save && invalid.value)) return
  pending.value = true
  try {
    const result = await api<HistorySettings>(
      'history/settings',
      save ? 'PUT' : 'GET',
      save ? draft.value : undefined,
    )
    if (disposed) return
    saved.value = result
    draft.value = { ...result }
    confirmed.value = save
  } catch (cause) {
    if (!disposed) emit('error', cause)
  } finally {
    pending.value = false
  }
}
onMounted(() => void sync(false))
</script>
<template>
  <div class="settings-section" data-ui="history-settings">
    <template v-if="draft">
      <VeyCheckbox v-model="draft.enabled" :disabled="pending" data-ui="capture-enabled">{{
        t('保存单次请求的响应正文', 'Save single-request response bodies')
      }}</VeyCheckbox>
      <p class="settings-hint">
        {{
          t(
            '仅保存文本正文和筛选后的响应头。正文可能含有敏感信息，有权访问该实例的用户均可查看。关闭后停止新增，已有正文按保留策略清理。',
            'Text and selected headers are stored for everyone with access to this instance. Bodies may contain sensitive data. Disabling stops new captures. Existing data expires under this policy.',
          )
        }}
      </p>
      <div class="policy-fields">
        <VeyFormItem
          v-for="field in fields"
          :key="field.key"
          :label="field.label"
          :for="'history-' + field.key"
        >
          <VeyInput
            :id="'history-' + field.key"
            :model-value="draft[field.key]"
            :disabled="pending"
            type="number"
            :min="1"
            :max="field.max"
            :step="1"
            @update:model-value="draft[field.key] = Number($event)"
          />
          <small>1 – {{ field.max }}</small>
        </VeyFormItem>
      </div>
      <p class="settings-hint">
        {{
          t(
            '单条上限只对新响应生效。保存后立即清理超出条数或期限的正文，保留请求摘要。',
            'The size limit applies to new responses. Saving immediately removes bodies beyond the count or age limit and keeps summaries.',
          )
        }}
      </p>
      <div class="actions">
        <VeyButton
          type="primary"
          data-ui="save-history-settings"
          :disabled="invalid || !changed"
          :loading="pending"
          @click="sync(true)"
          >{{ t('保存', 'Save') }}</VeyButton
        >
        <span v-if="invalid" role="alert">{{
          t('请填写范围内的整数。', 'Enter integers within the indicated ranges.')
        }}</span>
        <span v-else-if="confirmed && !changed" role="status">{{ t('已保存', 'Saved') }}</span>
      </div>
    </template>
    <span v-else-if="pending">{{ t('正在读取配置', 'Loading settings') }}</span>
    <VeyButton v-else @click="sync(false)">{{ t('重试', 'Retry') }}</VeyButton>
  </div>
</template>
<style scoped>
.policy-fields {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(min(100%, 190px), 1fr));
  gap: var(--vdl-space-3);
}
small {
  color: var(--vdl-text-muted);
}
[role='alert'] {
  color: var(--vdl-danger);
}
</style>
