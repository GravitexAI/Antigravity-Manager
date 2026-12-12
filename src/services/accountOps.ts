// [GravitexAI] 账号运维接口：测活记录、批量测活、自动测活配置、账号级限流
import { request as invoke } from '../utils/request';

export interface HealthRecord {
    tested_at: number;
    success: boolean;
    model: string;
    duration_ms?: number | null;
    status?: number | null;
    message: string;
    consecutive_failures: number;
}

export interface HealthConfig {
    enabled: boolean;
    interval_minutes: number;
    fail_threshold: number;
    model: string;
    concurrency: number;
    last_run_at: number;
}

export interface AccountLimit {
    concurrency: number;
    rpm: number;
    /** 同优先级内被选中的相对概率，0/1 = 默认 */
    weight?: number;
}

export async function getAccountHealth(): Promise<{ config: HealthConfig; records: Record<string, HealthRecord> }> {
    return await invoke('get_account_health');
}

/** 不传 ids 测全部可测的号 */
export async function runAccountHealthTest(accountIds?: string[]): Promise<{ records: Record<string, HealthRecord> }> {
    return await invoke('run_account_health_test', accountIds && accountIds.length ? { account_ids: accountIds } : {});
}

export async function setAccountHealthConfig(patch: Partial<HealthConfig>): Promise<HealthConfig> {
    return await invoke('set_account_health_config', patch);
}

export async function listAccountLimits(): Promise<Record<string, AccountLimit>> {
    return await invoke('list_account_limits');
}

export async function setAccountLimit(accountId: string, limit: AccountLimit): Promise<void> {
    await invoke('set_account_limit', { accountId, ...limit });
}
