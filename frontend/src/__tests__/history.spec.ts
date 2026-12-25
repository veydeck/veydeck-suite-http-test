import { mount, flushPromises } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import RequestHistory from '@/components/RequestHistory.vue'
import HistorySettings from '@/components/HistorySettings.vue'

vi.mock('@/suite', () => ({ t: (zh: string) => zh }))
afterEach(() => vi.unstubAllGlobals())

describe('历史响应查看', () => {
  it('连续切换记录只展示最后选中的响应，忽略迟到的正文', async () => {
    const pending = Promise.withResolvers<Response>()
    const record = {
      id: 'b',
      method: 'GET',
      url: 'https://test',
      status: 200,
      elapsedMs: 10,
      launchedAtMs: 1,
      mediaType: 'text/plain',
      responseBytes: 3,
      bodyState: 'stored',
      payload: { body: 'new', truncated: false, headers: [] },
    }
    const fetch = vi
      .fn<typeof globalThis.fetch>()
      .mockReturnValueOnce(pending.promise)
      .mockResolvedValueOnce(Response.json(record))
    vi.stubGlobal('fetch', fetch)
    const wrapper = mount(RequestHistory, { props: { id: 'a', errorText: String } })
    await wrapper.setProps({ id: 'b' })
    await flushPromises()
    pending.resolve(
      Response.json({ ...record, id: 'a', payload: { ...record.payload, body: 'old' } }),
    )
    await flushPromises()
    expect(wrapper.get('pre').text()).toBe('new')
    expect(fetch).toHaveBeenCalledTimes(2)
    expect(fetch.mock.calls.map(([url]) => new URL(String(url)).pathname)).toEqual([
      '/api/request-records/a',
      '/api/request-records/b',
    ])
    wrapper.unmount()
  })

  it('查看已保存的正文与响应头，切换记录后清除旧预览', async () => {
    const summary = {
      id: 'a',
      name: '测试接口',
      environmentName: '测试环境',
      method: 'GET',
      url: 'https://test',
      status: 502,
      elapsedMs: 10,
      launchedAtMs: 1,
      mediaType: 'application/json',
      responseBytes: 8,
    }
    const fetch = vi
      .fn<typeof globalThis.fetch>()
      .mockResolvedValueOnce(
        Response.json({
          ...summary,
          bodyState: 'stored',
          payload: {
            body: '{"id":1}',
            truncated: false,
            headers: [{ name: 'etag', value: 'test-v1' }],
          },
        }),
      )
      .mockResolvedValueOnce(
        Response.json({ ...summary, id: 'b', bodyState: 'expired', payload: null }),
      )
    vi.stubGlobal('fetch', fetch)
    const wrapper = mount(RequestHistory, { props: { id: 'a', errorText: String } })
    await flushPromises()
    expect(wrapper.get('[data-ui="record-summary"]').text()).toContain('测试接口 · 测试环境')
    expect(wrapper.get('pre').text()).toBe('{\n  "id": 1\n}')
    await wrapper.get('.record-tabs').findAll('button')[1]!.trigger('click')
    expect(wrapper.get('[data-ui="response-headers"]').text()).toContain('test-v1')
    await wrapper.setProps({ id: 'b' })
    await flushPromises()
    expect(wrapper.find('[data-ui="message-preview"]').exists()).toBe(false)
    expect(wrapper.text()).toContain('正文已按保留策略清理')
    wrapper.unmount()
  })

  it('详情读取失败时可以重试，并引导用户开启正文保存', async () => {
    const fetch = vi
      .fn<typeof globalThis.fetch>()
      .mockRejectedValueOnce(Error('offline'))
      .mockResolvedValueOnce(
        Response.json({
          id: 'a',
          elapsedMs: 1,
          launchedAtMs: 1,
          responseBytes: 3,
          bodyState: 'disabled',
          payload: null,
        }),
      )
    vi.stubGlobal('fetch', fetch)
    const wrapper = mount(RequestHistory, { props: { id: 'a', errorText: String } })
    await flushPromises()
    expect(wrapper.emitted('error')).toHaveLength(1)
    await wrapper.get('button').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="open-history-settings"]').trigger('click')
    expect(wrapper.emitted('settings')).toHaveLength(1)
    wrapper.unmount()
  })

  it('无效保留上限禁止保存，保存失败不丢失已编辑的配置', async () => {
    const fetch = vi
      .fn<typeof globalThis.fetch>()
      .mockResolvedValueOnce(
        Response.json({ enabled: false, maxBodyKib: 1024, maxRecords: 500, retentionDays: 7 }),
      )
      .mockRejectedValueOnce(Error('offline'))
    vi.stubGlobal('fetch', fetch)
    const wrapper = mount(HistorySettings)
    await flushPromises()
    const amount = wrapper.get<HTMLInputElement>('#history-maxRecords')
    await amount.setValue(0)
    const save = wrapper.get('[data-ui="save-history-settings"]')
    expect(save.attributes('disabled')).toBeDefined()
    await amount.setValue(17)
    await save.trigger('click')
    await flushPromises()
    expect(wrapper.emitted('error')).toHaveLength(1)
    expect(amount.element.value).toBe('17')
    wrapper.unmount()
  })
})
