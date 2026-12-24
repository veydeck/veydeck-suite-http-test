<script setup lang="ts">
import { watch } from 'vue'
import { VeyButton, VeyIcon, VeyInput } from '@veydeck/vue'
import type { Field } from '../api'
import { t } from '../suite'

defineProps<{ label: string }>()
const fields = defineModel<Field[]>({ required: true })

/** 在当前键值对列表末尾插入一个空白行。 */
function addField() {
  fields.value.push({ name: '', value: '' })
}

watch(
  () => fields.value.length,
  (length) => {
    if (length === 0) addField()
  },
  { immediate: true },
)
</script>

<template>
  <div role="group" :aria-label="label" data-ui="key-value-editor">
    <div v-for="(field, index) in fields" :key="index" class="field-row" data-ui="key-value-row">
      <VeyInput
        v-model="field.name"
        :aria-label="t('名称', 'Name')"
        :placeholder="t('名称', 'Name')"
      />
      <VeyInput
        v-model="field.value"
        :aria-label="t('值', 'Value')"
        :placeholder="t('值', 'Value')"
      />
      <VeyButton
        size="small"
        class="icon-button"
        :data-ui="index === fields.length - 1 ? 'add-field' : 'remove-field'"
        :title="index === fields.length - 1 ? t('新增', 'Add') : t('移除', 'Remove')"
        :aria-label="index === fields.length - 1 ? t('新增', 'Add') : t('移除', 'Remove')"
        @click="index === fields.length - 1 ? addField() : fields.splice(index, 1)"
      >
        <VeyIcon :name="index === fields.length - 1 ? 'plus' : 'x'" :size="14" />
      </VeyButton>
    </div>
  </div>
</template>
