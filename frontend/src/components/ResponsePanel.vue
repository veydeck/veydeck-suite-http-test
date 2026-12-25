<script setup lang="ts">
import { computed } from 'vue'
import { VeyEmpty, VeyTabs, VeyTag } from '@veydeck/vue'
import type { Preview } from '@/api'
import { t } from '@/suite'
import MessagePreview from './MessagePreview.vue'

const props = defineProps<{ preview?: Preview }>()
const responseSection = defineModel<string>({ required: true })
const responseSections = computed(() => [
  { name: 'body', label: t('响应正文', 'Response body') },
  { name: 'headers', label: t('响应头', 'Response headers') },
])
/** 截断正文只标注预览大小，附件仍以文件详情为准。 */
const bodySize = computed(() => {
  if (!props.preview || props.preview.file) return ''
  const { bodyBytes, truncated } = props.preview
  const size = bodyBytes < 1024 ? bodyBytes + ' B' : (bodyBytes / 1024).toFixed(1) + ' KiB'
  return truncated ? t('预览 ', 'Preview ') + size : size
})
</script>

<template>
  <div class="request-panel-body response" data-ui="response">
    <template v-if="preview">
      <div class="inline response-summary">
        <VeyTag
          :type="preview.status >= 400 ? 'danger' : preview.status >= 300 ? 'warning' : 'success'"
        >
          {{ preview.status }}
        </VeyTag>
        <span>{{ preview.elapsedMs.toFixed(1) }} ms</span>
        <span v-if="bodySize" data-ui="body-size">{{ bodySize }}</span>
      </div>
      <MessagePreview :message="preview" :section="responseSection">
        <VeyTabs
          v-model="responseSection"
          variant="inline"
          class="request-content-tabs"
          :tabs="responseSections"
        />
      </MessagePreview>
    </template>
    <VeyEmpty
      v-else
      class="response-empty"
      :description="t('发送后在这里查看响应', 'Send a request to see its response')"
    />
  </div>
</template>

<style scoped>
.response .request-content-tabs {
  width: auto;
  flex: 1 0 max-content;
}
</style>
