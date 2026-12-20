import { computed, ref } from 'vue'
import { createSuiteBridge } from '@veydeck/suite-sdk'

/** 跟随 Veydeck 窗口、主题和语言。 */
export const bridge = createSuiteBridge({
  capabilities: ['theme', 'locale', 'window'],
  supportedLocales: ['zh-CN', 'en-US'],
  defaultLocale: 'zh-CN',
})

export const locale = ref('zh-CN')
export const glass = ref(bridge.getThemeSnapshot().glassEnabled)
bridge.subscribeLocale(({ locale: next }) => {
  locale.value = next
})
bridge.subscribeTheme((theme) => {
  glass.value = theme.glassEnabled
})
export const english = computed(() => locale.value.startsWith('en'))

/** 返回当前界面语言的文案。 */
export const t = (zh: string, en: string) => (english.value ? en : zh)
