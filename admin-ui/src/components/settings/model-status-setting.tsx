import { useEffect, useState } from 'react'
import { toast } from 'sonner'
import { SettingGroup, SettingSwitch } from '@/components/console/setting-row'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { useModelStatusRefresh, useSetModelStatusRefresh } from '@/hooks/use-credentials'
import { extractErrorMessage } from '@/lib/utils'

const MIN_MINUTES = 5
const MAX_MINUTES = 24 * 60

/** 账号模型状态定时刷新设置。@author wangzhong */
export function ModelStatusSetting() {
  const query = useModelStatusRefresh()
  const mutation = useSetModelStatusRefresh()
  const enabled = query.data?.enabled ?? false
  const savedMinutes = query.data ? Math.round(query.data.intervalSecs / 60) : undefined
  const [minutes, setMinutes] = useState('')
  const disabled = mutation.isPending || !query.data

  useEffect(() => {
    if (savedMinutes != null) setMinutes(String(savedMinutes))
  }, [savedMinutes])

  const value = Number(minutes)
  const valid = Number.isInteger(value) && value >= MIN_MINUTES && value <= MAX_MINUTES

  const save = (body: { enabled?: boolean; intervalSecs?: number }) =>
    mutation.mutate(body, {
      onSuccess: () => toast.success('已保存，最迟 30 秒后生效'),
      onError: (err) => toast.error('保存失败：' + extractErrorMessage(err)),
    })

  return (
    <SettingGroup
      title="账号模型状态刷新"
      description="定时查询全部启用账号的上游模型列表，账号页据此标记「无 Claude」。查询失败的账号保留上次结果。刷新结果同样用于调度。"
    >
      <SettingSwitch
        label="定时刷新"
        hint={query.isError ? '当前设置读取失败' : enabled ? '已开启' : '已关闭'}
        checked={enabled}
        onChange={(next) => save({ enabled: next })}
        pending={mutation.isPending}
        saved={mutation.isSuccess}
        disabled={disabled}
      />
      <div className="mt-3 flex flex-wrap items-center gap-2 text-sm">
        <span>刷新间隔（分钟）</span>
        <Input
          type="number"
          min={MIN_MINUTES}
          max={MAX_MINUTES}
          value={minutes}
          onChange={(e) => setMinutes(e.target.value)}
          disabled={disabled}
          className="h-8 w-28"
          aria-label="刷新间隔（分钟）"
        />
        <Button
          size="sm"
          disabled={disabled || !valid || value === savedMinutes}
          onClick={() => save({ intervalSecs: value * 60 })}
        >
          保存
        </Button>
        <span className="text-xs text-muted-foreground">{MIN_MINUTES} ~ {MAX_MINUTES}</span>
      </div>
    </SettingGroup>
  )
}
