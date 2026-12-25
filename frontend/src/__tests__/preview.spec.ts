import { mount, flushPromises } from '@vue/test-utils'
import { afterEach, describe, expect, it, vi } from 'vitest'
import { formatJson } from '@/jsonPreview'
import { responseHeadersJson } from '@/responseHeaders'
import MessagePreview from '@/components/MessagePreview.vue'

vi.mock('@/suite', () => ({ t: (zh: string) => zh }))

const message = {
  headers: [{ name: 'etag', value: 'abc' }],
  body: '{"id":9007199254740993}',
  truncated: false,
}

afterEach(() => vi.unstubAllGlobals())

describe('报文查看器', () => {
  it('只调整空白，保留原始数字、字符串转义、重复键与空容器', () => {
    const json = formatJson(String.raw`{"id":9007199254740993,"id":[1.00e+5,"a\":b\u0041",{},[]]}`)
    expect(json?.text).toBe(String.raw`{
  "id": 9007199254740993,
  "id": [
    1.00e+5,
    "a\":b\u0041",
    {},
    []
  ]
}`)
    expect(json?.tokens?.map((token) => token.text).join('')).toBe(json?.text)
    expect(formatJson('{"invalid":')).toBeUndefined()
  })

  it('大 JSON 停止着色后继续格式化', () => {
    const body = JSON.stringify(
      Array.from({ length: 5000 }, (_, id) => ({ id, value: '测试数据' })),
    )
    const json = formatJson(body)
    expect(json?.tokens).toBeUndefined()
    expect(json?.text).toBe(JSON.stringify(JSON.parse(body), null, 2))
  })

  it('合并大小写不同的重复头，保留独立值和特殊键', () => {
    const headers = [
      ...message.headers,
      { name: 'Set-Cookie', value: 'a=1' },
      { name: 'set-cookie', value: 'b=2' },
      { name: '__proto__', value: 'test' },
    ]
    expect(JSON.parse(responseHeadersJson(headers))).toEqual({
      ETag: 'abc',
      'Set-Cookie': ['a=1', 'b=2'],
      ['__proto__']: 'test',
    })
  })

  it('按当前视图复制，切换到截断报文后只允许复制原始预览', async () => {
    const writeText = vi.fn<(text: string) => Promise<void>>().mockResolvedValue(undefined)
    vi.stubGlobal('navigator', { clipboard: { writeText } })
    const wrapper = mount(MessagePreview, { props: { message, section: 'body' } })
    const copy = wrapper.get('[data-ui="copy-preview"]')
    await copy.trigger('click')
    await flushPromises()
    expect(writeText).toHaveBeenLastCalledWith('{\n  "id": 9007199254740993\n}')
    await wrapper.get('[data-ui="body-mode"]').findAll('button')[1]!.trigger('click')
    await copy.trigger('click')
    expect(writeText).toHaveBeenLastCalledWith(message.body)
    await wrapper.setProps({ section: 'headers' })
    await copy.trigger('click')
    expect(writeText).toHaveBeenLastCalledWith('ETag: abc')
    await wrapper.get('[data-ui="header-mode"]').findAll('button')[1]!.trigger('click')
    await copy.trigger('click')
    expect(writeText).toHaveBeenLastCalledWith('{\n  "ETag": "abc"\n}')
    await wrapper.setProps({ section: 'body', message: { ...message, truncated: true } })
    expect(wrapper.find('[data-ui="body-mode"]').exists()).toBe(false)
    expect(copy.text()).toBe('复制预览')
    expect(wrapper.get('pre').text()).toBe(message.body)
    await wrapper.setProps({
      message: { ...message, body: '', file: { name: 'a.zip', contentType: null, size: 5 } },
    })
    expect(wrapper.find('[data-ui="copy-preview"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="response-file"]').text()).toContain('a.zip')
    wrapper.unmount()
  })
})
