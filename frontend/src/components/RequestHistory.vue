<script setup lang="ts">
import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import { VeyButton, VeyEmpty, VeyTabs, VeyTag } from '@veydeck/vue'
import { api, type RequestDetail } from '@/api'
import { historyTime } from '@/historyTime'
import { t } from '@/suite'
import MessagePreview from './MessagePreview.vue'

const props = defineProps<{ id: string; errorText: (cause: unknown) => string }>()
const emit = defineEmits<{ error: [cause: unknown]; settings: [] }>()
const record = shallowRef<RequestDetail>()
const section = ref('body')
const failed = ref(false)
let sequence = 0
onScopeDispose(() => {
  sequence++
})
const tabs = computed(() => [
  { name: 'body', label: t('响应正文', 'Response body') },
  { name: 'headers', label: t('响应头', 'Response headers') },
])

/** 只展示当前选中的请求，忽略切换记录或离开页面后才返回的结果。 */
async function load() {
  const ticket = ++sequence
  failed.value = false
  try {
    const detail = await api<RequestDetail>('request-records/' + encodeURIComponent(props.id))
    if (ticket === sequence) record.value = detail
  } catch (cause) {
    if (ticket !== sequence) return
    failed.value = true
    emit('error', cause)
  }
}

watch(
  () => props.id,
  () => {
    record.value = undefined
    section.value = 'body'
    void load()
  },
  { immediate: true },
)

/** 说明未采集或已清理的原因。 */
function absence(record: RequestDetail) {
  const reasons = {
    disabled: t('发送时未开启正文保存', 'Capture was disabled'),
    expired: t('正文已按保留策略清理', 'Body removed by retention policy'),
    legacy: t('此历史记录仅有摘要', 'This older record has a summary only'),
    binary: t('二进制或不支持的编码，仅保留摘要', 'Binary or unsupported encoding. Summary only.'),
    file: t('附件仅保留文件信息', 'Only file metadata is retained'),
    empty: t('响应正文为空', 'Empty response body'),
    failed: record.error ? props.errorText(record.error) : t('未收到响应', 'No response'),
    stored: '',
  }
  return reasons[record.bodyState]
}

/** 摘要区始终展示执行时的名称与环境，不跟随后续模板修改。 */
function metadata(record: RequestDetail) {
  return [
    record.mediaType,
    record.fileName,
    record.responseBytes === null
      ? null
      : (record.previewTruncated ? '≥ ' : '') + record.responseBytes.toLocaleString() + ' B',
  ]
    .filter(Boolean)
    .join(' · ')
}
</script>

<template>
  <div class="panel history-detail" data-ui="request-record-detail">
    <template v-if="record">
      <div class="summary" data-ui="record-summary" :data-record="record.id">
        <div class="inline">
          <strong>{{ t('请求记录', 'Request record') }}</strong>
          <span>{{ historyTime(record.launchedAtMs) }}</span>
          <VeyTag
            :type="
              !record.status || record.status >= 400
                ? 'danger'
                : record.status >= 300
                  ? 'warning'
                  : 'success'
            "
            >{{ record.status ?? t('失败', 'Failed') }}</VeyTag
          >
          <span>{{ record.elapsedMs.toFixed(1) }} ms</span>
        </div>
        <div
          v-if="record.name || record.environmentName"
          class="ellipsis"
          :title="[record.name, record.environmentName].filter(Boolean).join(' · ')"
        >
          {{ [record.name, record.environmentName].filter(Boolean).join(' · ') }}
        </div>
        <div class="ellipsis" :title="record.url ?? undefined">
          <b>{{ record.method }}</b> {{ record.url }}
        </div>
        <div v-if="metadata(record)" class="ellipsis" :title="metadata(record)">
          {{ metadata(record) }}
        </div>
      </div>
      <MessagePreview v-if="record.payload" :message="record.payload" :section="section">
        <VeyTabs v-model="section" class="record-tabs" variant="inline" :tabs="tabs" />
      </MessagePreview>
      <div v-else class="history-placeholder">
        <div class="reason">
          <VeyEmpty :description="absence(record)" />
          <VeyButton
            v-if="record.bodyState === 'disabled'"
            size="small"
            data-ui="open-history-settings"
            @click="emit('settings')"
            >{{ t('前往记录配置', 'History settings') }}</VeyButton
          >
        </div>
      </div>
    </template>
    <div v-else class="history-placeholder">
      <VeyButton v-if="failed" @click="load()">{{ t('重试', 'Retry') }}</VeyButton>
      <span v-else>{{ t('正在读取记录', 'Loading record') }}</span>
    </div>
  </div>
</template>
<style scoped>
.history-detail {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: min(360px, 100%);
  gap: var(--vdl-space-2);
  overflow-wrap: anywhere;
}
.summary {
  border-bottom: 1px solid var(--vdl-border-subtle);
  max-height: 42%;
  overflow: auto;
  flex: none;
  min-width: 0;
  padding-block: var(--vdl-space-2);
  color: var(--vdl-text-secondary);
  line-height: 1.65;
  font-size: var(--vdl-font-body-sm);
  font-variant-numeric: tabular-nums;
}
.summary b,
.summary strong {
  color: var(--vdl-text-primary);
}
.ellipsis {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.reason {
  display: grid;
  justify-items: center;
  gap: var(--vdl-space-2);
  color: var(--vdl-text-muted);
}
.history-detail .record-tabs {
  width: auto;
  flex: 1 0 max-content;
}
</style>
