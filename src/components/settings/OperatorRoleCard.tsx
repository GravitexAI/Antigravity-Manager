// [GravitexAI] 上号员密码：用它登录只能上号、看账号与用量，不能改配置、看日志、导出凭证
import { useEffect, useState } from 'react';
import { request as invoke } from '../../utils/request';
import { showToast } from '../common/ToastContainer';

export default function OperatorRoleCard() {
    const [enabled, setEnabled] = useState<boolean | null>(null);
    const [password, setPassword] = useState('');
    const [saving, setSaving] = useState(false);

    useEffect(() => {
        invoke<{ enabled: boolean }>('get_operator_role')
            .then(r => setEnabled(!!r?.enabled))
            .catch(() => setEnabled(false));
    }, []);

    const save = async (pwd: string) => {
        setSaving(true);
        try {
            const r = await invoke<{ enabled: boolean }>('set_operator_role', { password: pwd });
            setEnabled(!!r?.enabled);
            setPassword('');
            showToast(r?.enabled ? '上号员密码已设置' : '上号员登录已关闭', 'success');
        } catch (err) {
            showToast(`保存失败：${err}`, 'error');
        } finally {
            setSaving(false);
        }
    };

    return (
        <div className="bg-white dark:bg-base-100 rounded-xl p-5 border border-gray-100 dark:border-base-200 shadow-sm">
            <div className="flex flex-wrap items-center justify-between gap-3">
                <div>
                    <div className="text-sm font-bold text-gray-900 dark:text-gray-100">
                        上号员登录
                        <span className={`ml-2 px-1.5 py-0.5 rounded text-[10px] ${enabled ? 'bg-emerald-50 text-emerald-700' : 'bg-gray-100 text-gray-500'}`}>
                            {enabled === null ? '读取中' : enabled ? '已开启' : '未开启'}
                        </span>
                    </div>
                    <div className="mt-1 text-xs text-gray-500 leading-relaxed">
                        给上号的人单独一个密码，在登录页输入它登录。只能看「账号管理」「Token 统计」，可以添加账号、导入凭证、设项目、测试、看用量；
                        不能改配置、看流量日志、导出凭证、删号、停用、改优先级。
                    </div>
                </div>
                <div className="flex items-center gap-2">
                    <input
                        type="password"
                        autoComplete="new-password"
                        className="w-44 px-2 py-1.5 rounded-lg border border-gray-200 dark:border-base-300 bg-white dark:bg-base-200 text-xs"
                        placeholder={enabled ? '输入新密码可修改' : '至少 8 位'}
                        value={password}
                        onChange={e => setPassword(e.target.value)}
                    />
                    <button
                        type="button"
                        disabled={saving || password.trim().length < 8}
                        className="px-3 py-1.5 rounded-lg text-xs font-semibold bg-blue-600 text-white hover:bg-blue-700 disabled:opacity-50"
                        onClick={() => save(password.trim())}
                    >
                        保存
                    </button>
                    {enabled && (
                        <button
                            type="button"
                            disabled={saving}
                            className="px-3 py-1.5 rounded-lg text-xs text-rose-600 border border-rose-200 hover:bg-rose-50 disabled:opacity-50"
                            onClick={() => { if (window.confirm('关闭后上号员密码立即失效，确定吗？')) save(''); }}
                        >
                            关闭
                        </button>
                    )}
                </div>
            </div>
        </div>
    );
}
