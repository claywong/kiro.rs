import { useMemo } from 'react'
import { useQuery, useMutation, useQueryClient, keepPreviousData } from '@tanstack/react-query'
import {
  getCredentials,
  setCredentialDisabled,
  setCredentialPriority,
  setCredentialLoadFactor,
  resetCredentialFailure,
  forceRefreshToken,
  clearThrottle,
  getCredentialBalance,
  getCredentialModels,
  getCurrentCredentialModels,
  testModel,
  addCredential,
  deleteCredential,
  updateCredential,
  updateRefreshToken,
  getLoadBalancingMode,
  setLoadBalancingMode,
  getApiDomain,
  setApiDomain,
  getToolCompatibilityMode,
  setToolCompatibilityMode,
  getCreateResponseMode,
  setCreateResponseMode,
  getModelStatusRefresh,
  setModelStatusRefresh,
  getAccountThrottleConfig,
  setAccountThrottleConfig,
  getRateLimitSameCredentialConfig,
  getSpeedCredentialsExcludeConfig,
  getShortSpeedConfig,
  getSpeedCredentialsMinTokensConfig,
  setRateLimitSameCredentialConfig,
  setSpeedCredentialsExcludeConfig,
  setShortSpeedConfig,
  setSpeedCredentialsMinTokensConfig,
  getModelApiRetryConfig,
  setModelApiRetryConfig,
  getAccountRpmLimitConfig,
  setAccountRpmLimitConfig,
  getQuotaResetRecoveryConfig,
  setQuotaResetRecoveryConfig,
  getRefusalFallbackConfig,
  setRefusalFallbackConfig,
  getSelfHealConfig,
  setSelfHealConfig,
  getLogGovernanceConfig,
  setLogGovernanceConfig,
  getCacheMeteringConfig,
  setCacheMeteringConfig,
  getGlobalProxy,
  setGlobalProxy,
  getCustomModels,
  setCustomModels,
  getCustomHeaders,
  setCustomHeaders,
  getUpdateConfig,
  setUpdateConfig,
  resetSuccessCount,
  resetAllSuccessCount,
  getCredentialMetadataSchema,
  setCredentialMetadataSchema,
} from '@/api/credentials'
// 本地新增接口单独成行，避免上游改动同一 import 块时反复冲突。
import { getRecentSpend } from '@/api/credentials'
import type {
  AddCredentialRequest,
  CustomModelItem,
  SetCustomHeadersRequest,
  SetGlobalProxyRequest,
  SetUpdateConfigRequest,
  UpdateCredentialRequest,
  UpdateRefreshTokenRequest,
  CredentialMetadataSchemaConfig,
  CredentialQueryParams,
  RefusalFallbackConfigPatch,
} from '@/types/api'

// 查询凭据列表（支持分页、搜索、过滤、排序）
export function useCredentials(params?: CredentialQueryParams) {
  return useQuery({
    queryKey: ['credentials', params],
    queryFn: () => getCredentials(params),
    placeholderData: keepPreviousData,
    refetchInterval: 30000, // 每 30 秒刷新一次
  })
}

/** 凭据 id → 当前所属分组，供请求日志等按凭据展示分组 */
export function useCredentialGroups(): Map<number, string[]> {
  const { data } = useCredentials()
  return useMemo(
    () => new Map((data?.credentials ?? []).map((c) => [c.id, c.groups ?? []])),
    [data],
  )
}

/**
 * 查询各凭据近 1 分钟消耗的额度（credits）
 *
 * 这是个瞬时观测量，后端窗口只有 60 秒，刷新间隔取 15 秒，保证窗口内至少采到几次；
 * 不做 placeholderData，读数宁可短暂空缺也不要显示过期值。
 */
export function useRecentSpend() {
  return useQuery({
    queryKey: ['credentials', 'recent-spend'],
    queryFn: getRecentSpend,
    refetchInterval: 15_000,
    staleTime: 5_000,
    refetchOnWindowFocus: false,
  })
}

export function useCredentialMetadataSchema() {
  return useQuery({
    queryKey: ['credential-metadata-schema'],
    queryFn: getCredentialMetadataSchema,
  })
}

export function useSetCredentialMetadataSchema() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (config: CredentialMetadataSchemaConfig) =>
      setCredentialMetadataSchema(config),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credential-metadata-schema'] })
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 查询凭据余额
export function useCredentialBalance(id: number | null) {
  return useQuery({
    queryKey: ['credential-balance', id],
    queryFn: () => getCredentialBalance(id!),
    enabled: id !== null,
    retry: false, // 余额查询失败时不重试（避免重复请求被封禁的账号）
  })
}

// 查询凭据当前可用的模型列表（按需实时查询上游）
export function useCredentialModels(id: number | null) {
  return useQuery({
    queryKey: ['credential-models', id],
    queryFn: () => getCredentialModels(id!),
    enabled: id !== null,
    staleTime: 0, // 始终视为过期，每次打开对话框都实时查上游
    retry: false, // 失败不重试，避免对被封禁/异常账号反复请求
  })
}

// 使用账号池当前选中的可用凭据查询模型列表
export function useCurrentCredentialModels(enabled: boolean) {
  return useQuery({
    queryKey: ['current-credential-models'],
    queryFn: getCurrentCredentialModels,
    enabled,
    staleTime: 0, // 始终视为过期，每次打开对话框都实时查上游
    retry: false,
  })
}

// 对模型发送真实请求；credentialId 存在时定向测试该凭据
export function useTestModel() {
  return useMutation({
    mutationFn: ({
      modelId,
      credentialId,
    }: {
      modelId: string
      credentialId?: number | null
    }) => testModel(modelId, credentialId),
  })
}

// 设置禁用状态
export function useSetDisabled() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, disabled }: { id: number; disabled: boolean }) =>
      setCredentialDisabled(id, disabled),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 设置优先级
export function useSetPriority() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, priority }: { id: number; priority: number }) =>
      setCredentialPriority(id, priority),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 设置负载因子（均衡模式下的调度权重）
export function useSetLoadFactor() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, loadFactor }: { id: number; loadFactor: number }) =>
      setCredentialLoadFactor(id, loadFactor),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 重置失败计数
export function useResetFailure() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: number) => resetCredentialFailure(id),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 强制刷新 Token
export function useForceRefreshToken() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: number) => forceRefreshToken(id),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 解除账号级限流冷却
export function useClearThrottle() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: number) => clearThrottle(id),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 添加新凭据
export function useAddCredential() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (req: AddCredentialRequest) => addCredential(req),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 删除凭据
export function useDeleteCredential() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: number) => deleteCredential(id),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 重置单个凭据的成功次数
export function useResetSuccessCount() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (id: number) => resetSuccessCount(id),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 重置所有凭据的成功次数
export function useResetAllSuccessCount() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: () => resetAllSuccessCount(),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 更新已禁用凭据的 refreshToken
export function useUpdateRefreshToken() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, req }: { id: number; req: UpdateRefreshTokenRequest }) =>
      updateRefreshToken(id, req),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 更新凭据可编辑字段
export function useUpdateCredential() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: ({ id, req }: { id: number; req: UpdateCredentialRequest }) =>
      updateCredential(id, req),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
    },
  })
}

// 获取负载均衡模式
export function useLoadBalancingMode() {
  return useQuery({
    queryKey: ['loadBalancingMode'],
    queryFn: getLoadBalancingMode,
  })
}

// 设置负载均衡模式
export function useSetLoadBalancingMode() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setLoadBalancingMode,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['loadBalancingMode'] })
      queryClient.invalidateQueries({ queryKey: ['credentials'] })
      queryClient.invalidateQueries({ queryKey: ['current-credential-models'] })
    },
  })
}

// 获取上游域名
export function useApiDomain() {
  return useQuery({
    queryKey: ['apiDomain'],
    queryFn: getApiDomain,
  })
}

// 设置上游域名
export function useSetApiDomain() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setApiDomain,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['apiDomain'] })
    },
  })
}

export function useToolCompatibilityMode() {
  return useQuery({
    queryKey: ['toolCompatibilityMode'],
    queryFn: getToolCompatibilityMode,
  })
}

export function useSetToolCompatibilityMode() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setToolCompatibilityMode,
    onSuccess: async (data) => {
      await queryClient.cancelQueries({ queryKey: ['toolCompatibilityMode'] })
      queryClient.setQueryData(['toolCompatibilityMode'], data)
    },
  })
}

export function useCreateResponseMode() {
  return useQuery({
    queryKey: ['createResponseMode'],
    queryFn: getCreateResponseMode,
  })
}

export function useSetCreateResponseMode() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setCreateResponseMode,
    onSuccess: async (data) => {
      await queryClient.cancelQueries({ queryKey: ['createResponseMode'] })
      queryClient.setQueryData(['createResponseMode'], data)
    },
  })
}

export function useModelStatusRefresh() {
  return useQuery({
    queryKey: ['modelStatusRefresh'],
    queryFn: getModelStatusRefresh,
  })
}

export function useSetModelStatusRefresh() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setModelStatusRefresh,
    onSuccess: (data) => queryClient.setQueryData(['modelStatusRefresh'], data),
  })
}

// 获取账号级 429 限流故障转移配置
export function useAccountThrottleConfig() {
  return useQuery({
    queryKey: ['accountThrottleConfig'],
    queryFn: getAccountThrottleConfig,
  })
}

// 更新账号级 429 限流故障转移配置
export function useSetAccountThrottleConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setAccountThrottleConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['accountThrottleConfig'] })
    },
  })
}

// 获取用户级 429「原号重试」配置
export function useRateLimitSameCredentialConfig() {
  return useQuery({
    queryKey: ['rateLimitSameCredentialConfig'],
    queryFn: getRateLimitSameCredentialConfig,
  })
}

// 更新用户级 429「原号重试」配置
export function useSetRateLimitSameCredentialConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setRateLimitSameCredentialConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['rateLimitSameCredentialConfig'] })
    },
  })
}

// 获取速刷号小模型排除配置
export function useSpeedCredentialsExcludeConfig() {
  return useQuery({
    queryKey: ['speedCredentialsExcludeConfig'],
    queryFn: getSpeedCredentialsExcludeConfig,
  })
}

// 更新速刷号小模型排除配置
export function useSetSpeedCredentialsExcludeConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setSpeedCredentialsExcludeConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['speedCredentialsExcludeConfig'] })
    },
  })
}

// 获取速刷号最小 token 门槛配置
export function useSpeedCredentialsMinTokensConfig() {
  return useQuery({
    queryKey: ['speedCredentialsMinTokensConfig'],
    queryFn: getSpeedCredentialsMinTokensConfig,
  })
}

// 更新速刷号最小 token 门槛配置
export function useSetSpeedCredentialsMinTokensConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setSpeedCredentialsMinTokensConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['speedCredentialsMinTokensConfig'] })
    },
  })
}

// 获取短速刷配置
export function useShortSpeedConfig() {
  return useQuery({
    queryKey: ['shortSpeedConfig'],
    queryFn: getShortSpeedConfig,
  })
}

// 更新短速刷配置
export function useSetShortSpeedConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setShortSpeedConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['shortSpeedConfig'] })
    },
  })
}

// 获取普通模型 API 429 自动重试配置
export function useModelApiRetryConfig() {
  return useQuery({
    queryKey: ['modelApiRetryConfig'],
    queryFn: getModelApiRetryConfig,
  })
}

// 更新普通模型 API 429 自动重试配置
export function useSetModelApiRetryConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setModelApiRetryConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['modelApiRetryConfig'] })
    },
  })
}

// 获取单账号 RPM 限流配置
export function useAccountRpmLimitConfig() {
  return useQuery({
    queryKey: ['accountRpmLimitConfig'],
    queryFn: getAccountRpmLimitConfig,
  })
}

// 更新单账号 RPM 限流配置
export function useSetAccountRpmLimitConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setAccountRpmLimitConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['accountRpmLimitConfig'] })
    },
  })
}

export function useQuotaResetRecoveryConfig() {
  return useQuery({
    queryKey: ['quotaResetRecoveryConfig'],
    queryFn: getQuotaResetRecoveryConfig,
  })
}

export function useSetQuotaResetRecoveryConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setQuotaResetRecoveryConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['quotaResetRecoveryConfig'] })
    },
  })
}

// 获取内容过滤拒答自动回退配置（30s 刷新以观察回退/粘性统计）
export function useRefusalFallbackConfig() {
  return useQuery({
    queryKey: ['refusalFallbackConfig'],
    queryFn: getRefusalFallbackConfig,
    refetchInterval: 30_000,
  })
}

// 更新内容过滤拒答自动回退配置
export function useSetRefusalFallbackConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (patch: RefusalFallbackConfigPatch) => setRefusalFallbackConfig(patch),
    onSuccess: (data) => {
      queryClient.setQueryData(['refusalFallbackConfig'], data)
      queryClient.invalidateQueries({ queryKey: ['refusalFallbackConfig'] })
    },
  })
}

// 获取自愈治理配置（30s 刷新以便观测 consecutiveRounds/totalCount 变化）
export function useSelfHealConfig() {
  return useQuery({
    queryKey: ['selfHealConfig'],
    queryFn: getSelfHealConfig,
    refetchInterval: 30_000,
  })
}

// 更新自愈治理配置
export function useSetSelfHealConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setSelfHealConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['selfHealConfig'] })
    },
  })
}

// 获取日志治理配置
export function useLogGovernanceConfig() {
  return useQuery({
    queryKey: ['logGovernanceConfig'],
    queryFn: getLogGovernanceConfig,
  })
}

// 更新日志治理配置
export function useSetLogGovernanceConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setLogGovernanceConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['logGovernanceConfig'] })
    },
  })
}

// 获取 prompt cache 计量模拟开关
export function useCacheMeteringConfig() {
  return useQuery({
    queryKey: ['cacheMeteringConfig'],
    queryFn: getCacheMeteringConfig,
  })
}

// 切换 prompt cache 计量模拟开关
export function useSetCacheMeteringConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: setCacheMeteringConfig,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['cacheMeteringConfig'] })
    },
  })
}

// 全局出站代理。此前只在代理池弹窗里内联查询，设置页需要独立入口，
// 抽成 hook 后两处共用同一份缓存（queryKey 与弹窗保持一致：'global-proxy'）。
export function useGlobalProxy() {
  return useQuery({
    queryKey: ['global-proxy'],
    queryFn: getGlobalProxy,
  })
}

export function useSetGlobalProxy() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (req: SetGlobalProxyRequest) => setGlobalProxy(req),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['global-proxy'] })
    },
  })
}

// 自定义模型配置
export function useCustomModels() {
  return useQuery({
    queryKey: ['custom-models'],
    queryFn: getCustomModels,
  })
}

export function useSetCustomModels() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (req: { models: CustomModelItem[] }) =>
      setCustomModels(req),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['custom-models'] })
    },
  })
}

// 自定义响应头配置
export function useCustomHeaders() {
  return useQuery({
    queryKey: ['custom-headers'],
    queryFn: getCustomHeaders,
  })
}

export function useSetCustomHeaders() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (req: SetCustomHeadersRequest) => setCustomHeaders(req),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['custom-headers'] })
    },
  })
}

// 镜像在线更新配置（GitHub Token / 无人值守自动更新）
export function useUpdateConfig() {
  return useQuery({
    queryKey: ['update-config'],
    queryFn: getUpdateConfig,
  })
}

export function useSetUpdateConfig() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: (req: SetUpdateConfigRequest) => setUpdateConfig(req),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ['update-config'] })
    },
  })
}
