<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { VeyButton } from '@veydeck/vue'
import type { Preview } from '../api'
import { t } from '../suite'

const props = defineProps<{ message: Pick<Preview, 'body' | 'truncated' | 'file'> }>()
const content = ref<HTMLElement>()
const copyState = ref<'ready' | 'copied' | 'selected'>('ready')
watch(
  () => props.message,
  () => {
    copyState.value = 'ready'
  },
)

/** 仅对完整的小型 JSON 着色，保留原始数字和转义字符。 */
const tokens = computed(() => {
  const { body, truncated } = props.message
  if (truncated || body.length > 65536) return null
  try {
    JSON.parse(body)
  } catch {
    return null
  }
  const parts = body.match(/"(?:\\.|[^"\\])*"|[{}[\],:]|[^\s{}[\],:"]+/g) ?? []
  if (parts.length > 4096) return null
  let depth = 0
  const newline = () => '\n' + '  '.repeat(Math.min(depth, 32))
  return parts.map((text, i) => {
    const next = parts[i + 1]
    const prev = parts[i - 1]
    if (text === '{' || text === '[') {
      depth++
      return { text: text + (next === '}' || next === ']' ? '' : newline()) }
    }
    if (text === '}' || text === ']') {
      depth--
      return { text: (prev === '{' || prev === '[' ? '' : newline()) + text }
    }
    if (text === ',') return { text: ',' + newline() }
    if (text === ':') return { text: ': ' }
    return { text, kind: next === ':' ? 'key' : text.startsWith('"') ? 'string' : 'literal' }
  })
})

/** 只复制预览范围，浏览器限制剪贴板时选中文本供手动复制。 */
async function copyPreview() {
  const node = content.value
  if (!node) return
  try {
    await navigator.clipboard.writeText(props.message.body)
    copyState.value = 'copied'
  } catch {
    const range = document.createRange()
    range.selectNodeContents(node)
    const selection = window.getSelection()
    selection?.removeAllRanges()
    selection?.addRange(range)
    copyState.value = 'selected'
  }
}

/** 用二进制单位显示附件大小。 */
function fileSize(bytes: number) {
  if (bytes < 1024) return bytes + ' B'
  if (bytes < 1024 ** 2) return (bytes / 1024).toFixed(2) + ' KiB'
  return (bytes / 1024 ** 2).toFixed(2) + ' MiB'
}
</script>

<template>
  <div class="body-preview" data-ui="body-preview">
    <span v-if="message.file" data-ui="file-metadata">
      {{
        [
          message.file.name,
          message.file.contentType,
          message.file.size === null ? null : fileSize(message.file.size),
        ]
          .filter(Boolean)
          .join(' · ')
      }}
    </span>
    <template v-else>
      <div v-if="message.truncated || message.body.length > 16384" class="body-tools">
        <span v-if="message.truncated">{{ t('正文已截断', 'Body truncated') }}</span>
        <VeyButton size="small" data-ui="copy-preview" @click="copyPreview">
          {{
            copyState === 'copied'
              ? t('已复制', 'Copied')
              : copyState === 'selected'
                ? t('已选中，请手动复制', 'Selected, copy manually')
                : t('复制预览', 'Copy preview')
          }}
        </VeyButton>
      </div>
      <pre
        ref="content"
        tabindex="0"
      ><template v-if="tokens"><span v-for="(token,index) in tokens" :key="index" :data-kind="token.kind">{{ token.text }}</span></template><template v-else>{{ message.body }}</template></pre>
    </template>
  </div>
</template>

<style scoped>
.body-preview {
  width: 100%;
  min-width: 0;
  overflow-wrap: anywhere;
}
.body-tools {
  display: flex;
  align-items: center;
  gap: var(--vdl-space-2);
  margin-bottom: var(--vdl-space-2);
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
