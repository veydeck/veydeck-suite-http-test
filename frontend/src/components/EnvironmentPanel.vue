<script setup lang="ts">
import { computed } from 'vue'
import { VeyButton, VeyFormItem, VeyInput, VeyTabs } from '@veydeck/vue'
import type { Field } from '../api'
import { t } from '../suite'
import FieldEditor from './FieldEditor.vue'

defineProps<{
  saved: boolean
  active: boolean
  builtIn: boolean
  busy: boolean
}>()
const emit = defineEmits<{ save: []; delete: []; activate: [] }>()
const section = defineModel<string>('section', { required: true })
const name = defineModel<string>('name', { required: true })
const fields = defineModel<Field[]>('fields', { required: true })
const temporary = defineModel<string>('temporary', { required: true })
const tabs = computed(() => [
  { name: 'environment', label: t('环境变量', 'Environment variables') },
  { name: 'temporary', label: t('临时变量', 'Temporary variables') },
])
</script>

<template>
  <section class="panel workspace-panel environment-panel" data-ui="environment-panel">
    <VeyTabs v-model="section" variant="inline" :tabs="tabs" />
    <template v-if="section === 'environment'">
      <div class="environment-toolbar">
        <VeyInput
          v-model="name"
          :disabled="builtIn"
          :aria-label="t('环境名称', 'Environment name')"
          :placeholder="t('未命名环境', 'Untitled environment')"
        />
        <div class="actions">
          <VeyButton v-if="saved && !builtIn" :disabled="busy" @click="emit('delete')">
            {{ t('删除', 'Delete') }}
          </VeyButton>
          <VeyButton v-if="saved" :disabled="busy || active" @click="emit('activate')">
            {{ active ? t('当前环境', 'Active environment') : t('设为当前', 'Set as active') }}
          </VeyButton>
          <VeyButton type="primary" :disabled="busy || !name.trim()" @click="emit('save')">
            {{ t('保存', 'Save') }}
          </VeyButton>
        </div>
      </div>
      <FieldEditor v-model="fields" :label="t('环境变量', 'Environment variables')" />
    </template>
    <div v-else class="settings-section">
      <VeyFormItem
        :label="t('执行变量（JSON）', 'Execution variables (JSON)')"
        :hint="
          t(
            '仅在当前页面会话中保留，同名临时变量优先。',
            'Temporary values apply to this page session and override matching environment variables.',
          )
        "
        for="http-test-variables"
      >
        <VeyInput
          id="http-test-variables"
          v-model="temporary"
          type="textarea"
          class="code-input"
          placeholder='{"token": "…"}'
          :rows="4"
        />
      </VeyFormItem>
    </div>
  </section>
</template>
