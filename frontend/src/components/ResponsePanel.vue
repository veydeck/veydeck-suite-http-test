<script setup lang="ts">
import { computed } from 'vue'
import { VeyAlert, VeyDescriptions, VeyEmpty, VeyTabs, VeyTag } from '@veydeck/vue'
import type { Preview } from '@/api'
import { displayResponseHeader } from '@/responseHeaders'
import { t } from '@/suite'
import BodyPreview from './BodyPreview.vue'

const props = defineProps<{ preview?: Preview; responseError: string }>()
const responseSection = defineModel<string>({ required: true })
const responseSections = computed(() => [
  { name: 'body', label: t('响应正文', 'Response body') },
  { name: 'headers', label: t('响应头', 'Response headers') },
])
/** 展示服务端提供的文件名称、类型和大小。 */
const responseFileDetails = computed(() => {
  const file = props.preview?.file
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
      </div>
      <VeyTabs
        v-model="responseSection"
        variant="inline"
        class="request-content-tabs"
        :tabs="responseSections"
      />
    </template>
    <div
      v-if="preview || responseError"
      class="response-content"
      data-ui="response-content"
      tabindex="0"
      role="region"
      :aria-label="t('响应内容', 'Response content')"
    >
      <VeyAlert v-if="responseError" type="error" data-ui="response-error" role="alert">
        {{ responseError }}
      </VeyAlert>
      <template v-else-if="preview">
        <VeyDescriptions
          v-if="responseSection === 'headers'"
          class="response-details"
          data-ui="response-headers"
          :items="
            preview.headers.map((field) => ({
              label: displayResponseHeader(field.name),
              value: field.value,
            }))
          "
          :column="1"
        />
        <VeyDescriptions
          v-else-if="preview.file"
          class="response-details"
          data-ui="response-file"
          :items="responseFileDetails"
          :column="1"
        />
        <BodyPreview v-else-if="preview.body" :message="preview" />
      </template>
    </div>
    <VeyEmpty
      v-else
      class="response-empty"
      :description="t('发送后在这里查看响应', 'Send a request to see its response')"
    />
  </div>
</template>
