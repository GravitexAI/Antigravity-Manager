// [GravitexAI] Token 统计按企业项目（组织）汇总：同一组织的号共用周额度，按组织看用量最直观
import { useEffect, useMemo } from 'react';
import { Building2 } from 'lucide-react';
import { useAccountStore } from '../../stores/useAccountStore';

interface AccountRow {
    account_email: string;
    total_input_tokens: number;
    total_output_tokens: number;
    total_cached_tokens: number;
    total_tokens: number;
    request_count: number;
}

const fmt = (n: number) =>
    n >= 1e9 ? `${(n / 1e9).toFixed(2)}B` : n >= 1e6 ? `${(n / 1e6).toFixed(2)}M` : n >= 1e3 ? `${(n / 1e3).toFixed(1)}K` : String(n);

export function ProjectUsageCard({ accountData }: { accountData: AccountRow[] }) {
    const { accounts, fetchAccounts } = useAccountStore();
    useEffect(() => {
        if (accounts.length === 0) void fetchAccounts();
    }, [accounts.length, fetchAccounts]);

    const rows = useMemo(() => {
        const projectOf = new Map<string, string>();
        for (const a of accounts) {
            projectOf.set(a.email.toLowerCase(), (a.token?.project_id ?? a.project_id ?? '').trim());
        }
        const groups = new Map<string, { accounts: Set<string>; req: number; input: number; output: number; cached: number; total: number }>();
        for (const r of accountData) {
            const key = projectOf.get(r.account_email.toLowerCase()) ?? '';
            const g = groups.get(key) || { accounts: new Set<string>(), req: 0, input: 0, output: 0, cached: 0, total: 0 };
            g.accounts.add(r.account_email);
            g.req += r.request_count;
            g.input += r.total_input_tokens;
            g.output += r.total_output_tokens;
            g.cached += r.total_cached_tokens;
            g.total += r.total_tokens;
            groups.set(key, g);
        }
        return [...groups.entries()].sort((a, b) => b[1].total - a[1].total);
    }, [accounts, accountData]);

    if (rows.length === 0) return null;

    return (
        <div className="bg-white dark:bg-base-100 rounded-2xl p-4 sm:p-5 border border-gray-200/80 dark:border-base-200 shadow-sm">
            <h2 className="mb-4 text-[13px] font-semibold text-gray-900 dark:text-base-content flex items-center gap-2">
                <Building2 className="w-4 h-4 text-sky-500" />
                按企业项目（组织）汇总
                <span className="text-[11px] font-normal text-gray-400">同组织的号共用周额度；周额度在账号管理的用量条里看</span>
            </h2>
            <div className="overflow-x-auto">
                <table className="w-full text-xs">
                    <thead>
                        <tr className="border-b border-gray-200 dark:border-base-200 text-gray-400 text-[11px]">
                            <th className="text-left py-2 px-3 font-medium">企业项目</th>
                            <th className="text-right py-2 px-3 font-medium">账号数</th>
                            <th className="text-right py-2 px-3 font-medium">请求数</th>
                            <th className="text-right py-2 px-3 font-medium">输入</th>
                            <th className="text-right py-2 px-3 font-medium">输出</th>
                            <th className="text-right py-2 px-3 font-medium">缓存命中</th>
                            <th className="text-right py-2 px-3 font-medium">合计</th>
                        </tr>
                    </thead>
                    <tbody className="divide-y divide-gray-100 dark:divide-base-200">
                        {rows.map(([project, g]) => (
                            <tr key={project || '__none__'}>
                                <td className="py-2 px-3 font-mono text-gray-900 dark:text-base-content">{project || '未设置企业项目'}</td>
                                <td className="py-2 px-3 text-right font-mono text-gray-500">{g.accounts.size}</td>
                                <td className="py-2 px-3 text-right font-mono text-gray-500">{g.req.toLocaleString()}</td>
                                <td className="py-2 px-3 text-right font-mono text-blue-600 dark:text-blue-400">{fmt(g.input)}</td>
                                <td className="py-2 px-3 text-right font-mono text-purple-600 dark:text-purple-400">{fmt(g.output)}</td>
                                <td className="py-2 px-3 text-right font-mono text-sky-600 dark:text-sky-400">{fmt(g.cached)}</td>
                                <td className="py-2 px-3 text-right font-mono font-semibold text-gray-900 dark:text-base-content">{fmt(g.total)}</td>
                            </tr>
                        ))}
                    </tbody>
                </table>
            </div>
        </div>
    );
}
