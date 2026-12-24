import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { getRedaction, setRedaction } from '@/api/credentials'
import { SettingGroup, SettingSwitch } from '@/components/console/setting-row'
import { extractErrorMessage } from '@/lib/utils'

/** 请求内容脱敏全局开关。@author wangzhong */
export function RedactionSetting() {
  const queryClient = useQueryClient()
  const query = useQuery({ queryKey: ['redaction'], queryFn: getRedaction })
  const mutation = useMutation({
    mutationFn: setRedaction,
    onSuccess: (data) => {
      queryClient.setQueryData(['redaction'], data)
      toast.success('已保存，对新请求生效')
    },
    onError: (err) => toast.error('保存失败：' + extractErrorMessage(err)),
  })
  const enabled = query.data?.enabled ?? false

  return (
    <SettingGroup
      title="请求内容脱敏"
      description="发给 Kiro 前替换家目录用户名、git 用户名、邮箱、系统版本和时区，响应中还原用户名。仅覆盖 Anthropic Messages 接口。"
    >
      <SettingSwitch
        label="全局开启"
        hint={query.isError ? '当前设置读取失败' : enabled ? '已开启' : '已关闭'}
        checked={enabled}
        onChange={(next) => mutation.mutate(next)}
        pending={mutation.isPending}
        saved={mutation.isSuccess}
        disabled={mutation.isPending || !query.data}
      />
    </SettingGroup>
  )
}
