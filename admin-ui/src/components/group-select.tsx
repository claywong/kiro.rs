import { memo, useRef, useState } from 'react'
import { Checkbox } from '@/components/ui/checkbox'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuTrigger,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
} from '@/components/ui/dropdown-menu'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui/select'
import { ChevronDown, Check } from 'lucide-react'

// 哨兵值：shadcn Select 不允许 SelectItem 用空字符串作 value，
// 所以"不绑定"用一个 sentinel 占位，进出 onChange 时双向转换。
const NONE_VALUE = '__none__'

const NO_GROUPS_HINT_CLS =
  'text-xs text-muted-foreground italic px-1 py-2 leading-relaxed'

/** 提示用户去分组管理页注册新分组（取代旧版的"+ 新建分组"内联输入）。 */
function ManageGroupsHint() {
  return (
    <p className={NO_GROUPS_HINT_CLS}>
      还没有分组？前往
      <a href="#/groups" className="text-primary underline mx-1">
        分组管理
      </a>
      创建。分组名统一注册后才能在此选择，避免拼写漂移。
    </p>
  )
}

/** 单选分组：下拉选现有分组 / 不绑定。用于客户端 Key 绑定分组。
 *
 *  与改造前的差异：去掉"+ 新建分组"option（避免 typo 漂移）。
 *  新建分组请去 #/groups 管理页。
 */
export const GroupSingleSelect = memo(function GroupSingleSelect({
  value,
  options,
  onChange,
  disabled,
  noneLabel = '（不绑定）',
}: {
  value: string
  options: string[]
  onChange: (v: string) => void
  disabled?: boolean
  noneLabel?: string
}) {
  // 当前值不在已知选项里且非空 → "已删除分组的遗留引用"
  const isOrphan = value !== '' && !options.includes(value)
  // 与全站统一的 shadcn Select 用 NONE_VALUE 哨兵代替空字符串
  const selectValue = value === '' ? NONE_VALUE : value

  return (
    <div className="space-y-2">
      <Select
        value={selectValue}
        disabled={disabled}
        onValueChange={(v) => onChange(v === NONE_VALUE ? '' : v)}
      >
        <SelectTrigger className="h-10 rounded-xl px-3.5">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value={NONE_VALUE}>{noneLabel}</SelectItem>
          {options.map((g) => (
            <SelectItem key={g} value={g}>
              {g}
            </SelectItem>
          ))}
          {isOrphan && (
            <SelectItem value={value}>{value}（已注销）</SelectItem>
          )}
        </SelectContent>
      </Select>
      {options.length === 0 && <ManageGroupsHint />}
      {isOrphan && (
        <p className="text-xs text-amber-600">
          当前绑定的分组 &quot;{value}&quot; 已不在注册表，请重新选择或前往
          <a href="#/groups" className="text-primary underline mx-1">
            分组管理
          </a>
          重建同名分组。
        </p>
      )}
    </div>
  )
})

/** 多选分组：下拉菜单形式（点击展开 + 多选 checkbox）。用于账号(credential) groups 编辑。
 *
 *  与改造前的差异：
 *  - 收起时只显示一个按钮，节省空间
 *  - 多选能力保留（一个凭据可以同时属于多个分组）
 *  - 去掉"+ 新建分组"输入框，新建分组请去 #/groups 管理页
 */
export const GroupMultiSelect = memo(function GroupMultiSelect({
  value,
  options,
  onChange,
  disabled,
}: {
  value: string[]
  options: string[]
  onChange: (v: string[]) => void
  disabled?: boolean
}) {
  // 选项 = 已注册 ∪ 当前已选（含可能已注销的旧分组，便于用户取消）
  const allOptions = Array.from(new Set([...options, ...value])).sort()
  const orphans = value.filter((g) => !options.includes(g))

  const toggle = (g: string) => {
    if (value.includes(g)) onChange(value.filter((x) => x !== g))
    else onChange([...value, g])
  }

  // 触发器按钮的展示文案：未选 / 已选 N 个 / 单个分组直接显示名字
  const triggerLabel = (() => {
    if (value.length === 0) return '选择分组'
    if (value.length === 1) return value[0]
    return `已选 ${value.length} 个分组`
  })()

  return (
    <div className="space-y-2">
      {allOptions.length === 0 ? (
        <ManageGroupsHint />
      ) : (
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button
              type="button"
              variant="outline"
              disabled={disabled}
              className="w-full justify-between font-normal"
            >
              <span className={value.length === 0 ? 'text-muted-foreground' : ''}>
                {triggerLabel}
              </span>
              <ChevronDown className="h-4 w-4 opacity-50" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent
            align="start"
            // 与触发器按钮等宽，避免菜单过窄或溢出
            style={{ width: 'var(--radix-dropdown-menu-trigger-width)' }}
            className="max-h-72 overflow-y-auto"
          >
            <DropdownMenuLabel className="text-xs text-muted-foreground">
              选择分组（可多选）
            </DropdownMenuLabel>
            <DropdownMenuSeparator />
            {allOptions.map((g) => {
              const orphan = !options.includes(g)
              const checked = value.includes(g)
              return (
                <DropdownMenuItem
                  key={g}
                  // 阻止默认 close-on-select：分组管理是多选场景，选完一个还要继续选
                  onSelect={(e) => {
                    e.preventDefault()
                    toggle(g)
                  }}
                  className="cursor-pointer gap-2"
                >
                  <Checkbox checked={checked} className="pointer-events-none" />
                  <span className={`flex-1 ${orphan ? 'italic text-amber-600' : ''}`}>
                    {g}
                    {orphan && '（已注销）'}
                  </span>
                  {checked && <Check className="h-3.5 w-3.5 text-primary" />}
                </DropdownMenuItem>
              )
            })}
            <DropdownMenuSeparator />
            <DropdownMenuItem
              className="cursor-pointer text-xs text-muted-foreground"
              onSelect={(e) => {
                e.preventDefault()
                window.location.hash = '#/groups'
              }}
            >
              管理分组…
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      )}
      {value.length > 0 && (
        <p className="text-xs text-muted-foreground">
          已选：{value.join('、')}
        </p>
      )}
      {orphans.length > 0 && (
        <p className="text-xs text-amber-600">
          有 {orphans.length} 个分组已不在注册表，建议取消或前往
          <a href="#/groups" className="text-primary underline mx-1">
            分组管理
          </a>
          重建。
        </p>
      )}
    </div>
  )
})

/** 分组筛选下拉：分组多时可输入关键字过滤，回车选中第一项。
 *  value：'' = 全部分组，'__none__' = 未分组，其余为分组名。
 */
export const GroupFilterSelect = memo(function GroupFilterSelect({
  value,
  options,
  onChange,
  privacyMode,
}: {
  value: string
  options: string[]
  onChange: (v: string) => void
  privacyMode?: boolean
}) {
  const [keyword, setKeyword] = useState('')
  const [open, setOpen] = useState(false)
  const inputRef = useRef<HTMLInputElement>(null)

  const all = [
    { value: '', label: '全部分组' },
    { value: NONE_VALUE, label: '未分组' },
    ...options.map((g, i) => ({ value: g, label: privacyMode ? `分组 ${i + 1}` : g })),
  ]
  const needle = keyword.trim().toLowerCase()
  const matched = all.filter((o) => o.label.toLowerCase().includes(needle))
  const current =
    privacyMode && value && value !== NONE_VALUE
      ? '分组已隐藏'
      : (all.find((o) => o.value === value)?.label ?? value)

  const pick = (v: string) => {
    onChange(v)
    setOpen(false)
  }

  return (
    <DropdownMenu
      modal={false}
      open={open}
      onOpenChange={(next) => {
        setOpen(next)
        setKeyword('')
        // 菜单打开时 Radix 会先聚焦内容区，下一帧再把焦点交给输入框
        if (next) setTimeout(() => inputRef.current?.focus(), 0)
      }}
    >
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          title="按分组筛选凭据"
          className="inline-flex h-8 w-full items-center justify-between gap-1 rounded-md border border-border bg-card px-2.5 text-xs hover:bg-accent sm:w-[130px]"
        >
          <span className="truncate">{current}</span>
          <ChevronDown className="h-3.5 w-3.5 shrink-0 opacity-60" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-52">
        <Input
          ref={inputRef}
          value={keyword}
          placeholder="输入分组名筛选"
          className="mb-1 h-7 text-xs"
          onChange={(e) => setKeyword(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Escape') return
            // 阻止菜单的首字母跳转抢走输入
            e.stopPropagation()
            if (e.key === 'Enter' && !e.nativeEvent.isComposing && matched[0]) {
              e.preventDefault()
              pick(matched[0].value)
            }
          }}
        />
        <div className="max-h-72 overflow-y-auto">
          {matched.map((o) => (
            <DropdownMenuItem
              key={o.value || 'all'}
              // 悬停默认会抢焦点，导致输入中断
              onPointerMove={(e) => e.preventDefault()}
              onPointerLeave={(e) => e.preventDefault()}
              onSelect={() => pick(o.value)}
              className="cursor-pointer justify-between hover:bg-accent"
            >
              <span className="truncate">{o.label}</span>
              {o.value === value && <Check className="h-3.5 w-3.5 text-primary" />}
            </DropdownMenuItem>
          ))}
          {matched.length === 0 && (
            <p className="px-2 py-2 text-xs text-muted-foreground">没有匹配的分组</p>
          )}
        </div>
      </DropdownMenuContent>
    </DropdownMenu>
  )
})
