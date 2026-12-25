<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { VeyButton, VeyDescriptions, VeyTabs } from '@veydeck/vue'
import type { Preview } from '@/api'
import { formatJson } from '@/jsonPreview'
import { displayResponseHeader, responseHeadersJson } from '@/responseHeaders'
import { t } from '@/suite'

const props = defineProps<{
  message: Pick<Preview, 'body' | 'truncated' | 'file' | 'headers'>
  section?: string
}>()
const content = ref<HTMLElement>()
const copyState = ref<'ready' | 'copied' | 'selected'>('ready')
const bodyMode = ref('formatted')
const headerMode = ref('list')
const headers = computed(() => props.section === 'headers')
const truncated = computed(() => !headers.value && props.message.truncated)
const json = computed(() => {
  const { file, body, truncated } = props.message
  return file || !body || truncated ? undefined : formatJson(body)
})
const formatted = computed(() => !headers.value && bodyMode.value === 'formatted' && json.value)
const headerItems = computed(() =>
  props.message.headers.map(({ name, value }) => ({ label: displayResponseHeader(name), value })),
)
const fileItems = computed(() => {
  const file = props.message.file
  if (!file) return []
  return [
    { label: t('文件名', 'Filename'), value: file.name },
    { label: 'Content-Type', value: file.contentType ?? '—' },
    {
      label: t('大小', 'Size'),
      value: file.size === null ? t('未知', 'Unknown') : file.size.toLocaleString() + ' B',
    },
  ]
})

/** 渲染与复制共用同一份文本，列表模式逐行保留重复响应头。 */
const text = computed(() => {
  if (headers.value) {
    if (!props.message.headers.length) return ''
    return headerMode.value === 'json'
      ? responseHeadersJson(props.message.headers)
      : headerItems.value.map(({ label, value }) => label + ': ' + value).join('\n')
  }
  if (props.message.file) return ''
  return formatted.value ? formatted.value.text : props.message.body
})

watch(
  () => props.message,
  () => {
    bodyMode.value = 'formatted'
    headerMode.value = 'list'
  },
)
watch([() => props.message, headers, bodyMode, headerMode], () => {
  copyState.value = 'ready'
  if (content.value) content.value.scrollTop = 0
})

/** 剪贴板权限受限时选中当前内容，切换报文后丢弃迟到的复制反馈。 */
async function copyPreview() {
  const node = content.value
  const value = text.value
  if (!node || !value) return
  try {
    await navigator.clipboard.writeText(value)
    if (node === content.value && value === text.value) copyState.value = 'copied'
  } catch {
    if (node !== content.value || value !== text.value) return
    const range = document.createRange()
    range.selectNodeContents(node)
    const selection = window.getSelection()
    selection?.removeAllRanges()
    selection?.addRange(range)
    copyState.value = 'selected'
  }
}
</script>

<template>
  <div class="message-preview" :class="{ 'response-preview': section }" data-ui="message-preview">
    <div v-if="section || text" class="preview-toolbar" data-ui="preview-toolbar">
      <slot />
      <div v-if="text" class="preview-actions" data-ui="preview-actions">
        <span v-if="truncated">{{ t('正文已截断', 'Body truncated') }}</span>
        <VeyTabs
          v-if="headers"
          v-model="headerMode"
          variant="inline"
          class="mode-tabs"
          data-ui="header-mode"
          :tabs="[
            { name: 'list', label: t('列表', 'List') },
            { name: 'json', label: 'JSON' },
          ]"
        />
        <VeyTabs
          v-else-if="json"
          v-model="bodyMode"
          variant="inline"
          class="mode-tabs"
          data-ui="body-mode"
          :tabs="[
            { name: 'formatted', label: t('格式化', 'Formatted') },
            { name: 'raw', label: t('原始', 'Raw') },
          ]"
        />
        <VeyButton size="small" data-ui="copy-preview" @click="copyPreview">
          {{
            copyState === 'copied'
              ? t('已复制', 'Copied')
              : copyState === 'selected'
                ? t('已选中，请手动复制', 'Selected, copy manually')
                : truncated
                  ? t('复制预览', 'Copy preview')
                  : t('复制', 'Copy')
          }}
        </VeyButton>
      </div>
    </div>
    <div
      ref="content"
      :class="{ 'response-content': section }"
      :data-ui="section ? 'response-content' : 'step-content'"
      tabindex="0"
      role="region"
      :aria-label="section ? t('响应内容', 'Response content') : t('报文内容', 'Message content')"
    >
      <VeyDescriptions
        v-if="headers && headerMode === 'list'"
        class="response-details"
        data-ui="response-headers"
        :items="headerItems"
        :column="1"
      />
      <span v-else-if="!section && message.file" data-ui="file-metadata">
        {{ fileItems.map((item) => item.value).join(' · ') }}
      </span>
      <VeyDescriptions
        v-else-if="!headers && message.file"
        class="response-details"
        data-ui="response-file"
        :items="fileItems"
        :column="1"
      />
      <div v-else-if="!headers && !message.body" class="history-placeholder">
        {{ t('响应正文为空', 'Empty response body') }}
      </div>
      <pre
        v-else
        data-ui="body-preview"
      ><template v-if="formatted && formatted.tokens"><span v-for="(token,index) in formatted.tokens" :key="index" :data-kind="token.kind">{{ token.text }}</span></template><template v-else>{{ text }}</template></pre>
    </div>
  </div>
</template>

<style scoped>
.message-preview {
  width: 100%;
  min-width: 0;
  overflow-wrap: anywhere;
}
.response-preview {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
}
.preview-toolbar,
.preview-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--vdl-space-2);
}
.preview-toolbar {
  flex: none;
  margin-bottom: var(--vdl-space-2);
}
.preview-actions .mode-tabs {
  width: auto;
}
.preview-actions {
  margin-inline-start: auto;
  justify-content: flex-end;
  color: var(--vdl-text-secondary);
}
pre {
  font: 12px/1.6 var(--vdl-font-mono, monospace);
  margin: 0;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
[data-kind='key'] {
  color: var(--vdl-primary);
}
[data-kind='string'] {
  color: var(--vdl-success);
}
[data-kind='literal'] {
  color: var(--vdl-text-primary);
  font-weight: 600;
}
</style>
