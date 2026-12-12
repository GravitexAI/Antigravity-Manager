// [GravitexAI] 自动测活设置：开关、间隔、连续失败几次停用、测活模型、同时测几个号
import { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { X } from 'lucide-react';
import { setAccountHealthConfig, type HealthConfig } from '../../services/accountOps';
import { reloadAccountHealth, timeAgo, useAccountHealth } from '../../hooks/useAccountHealth';
import { showToast } from '../common/ToastContainer';

export default function HealthSettingsDialog({ onClose }: { onClose: () => void }) {
    const { config } = useAccountHealth();
    const [form, setForm] = useState<HealthConfig | null>(config);
    const [saving, setSaving] = useState(false);

    useEffect(() => {
        if (config && !form) setForm(config);
    }, [config, form]);

    const save = async () => {
        if (!form) return;
        setSaving(true);
        try {
            await setAccountHealthConfig({
                enabled: form.enabled,
                interval_minutes: Number(form.interval_minutes),
                fail_threshold: Number(form.fail_threshold),
                model: form.model,
                concurrency: Number(form.concurrency),
            });
            await reloadAccountHealth();
            showToast('自动测活设置已保存', 'success');
            onClose();
        } catch (err) {
            showToast(`保存失败：${err}`, 'error');
        } finally {
            setSaving(false);
        }
    };

    const input = 'w-24 px-2 py-1 rounded-lg border border-gray-200 dark:border-base-300 bg-white dark:bg-base-200 text-xs text-right';
    const row = 'flex items-center justify-between gap-4 py-2';

    return createPortal(
        <div className="modal modal-open z-[100]" onClick={e => e.stopPropagation()}>
            <div className="modal-box max-w-md p-0 bg-white dark:bg-base-100">
                <div className="flex items-center justify-between px-5 py-3 border-b border-gray-100 dark:border-base-200">
                    <div className="text-sm font-bold text-gray-900 dark:text-white">自动测活设置</div>
                    <button type="button" className="p-1.5 rounded-full hover:bg-gray-100 dark:hover:bg-base-200 text-gray-500" onClick={onClose}>
                        <X className="w-4 h-4" />
                    </button>
                </div>
                {!form ? (
                    <div className="px-5 py-8 text-center text-xs text-gray-400">读取中…</div>
                ) : (
                    <div className="px-5 py-3 text-xs text-gray-700 dark:text-gray-300 divide-y divide-gray-50 dark:divide-base-200">
                        <label className={row}>
                            <span>定时自动测活</span>
                            <input type="checkbox" className="toggle toggle-sm toggle-success" checked={form.enabled}
                                onChange={e => setForm({ ...form, enabled: e.target.checked })} />
                        </label>
                        <label className={row}>
                            <span>间隔（分钟，最少 5）</span>
                            <input type="number" min={5} className={input} value={form.interval_minutes}
                                onChange={e => setForm({ ...form, interval_minutes: Number(e.target.value) })} />
                        </label>
                        <label className={row}>
                            <span>连续失败几次自动停用</span>
                            <input type="number" min={1} className={input} value={form.fail_threshold}
                                onChange={e => setForm({ ...form, fail_threshold: Number(e.target.value) })} />
                        </label>
                        <label className={row}>
                            <span>测活模型（号上没有会自动换 flash）</span>
                            <input className={`${input} w-44 text-left`} value={form.model}
                                onChange={e => setForm({ ...form, model: e.target.value })} />
                        </label>
                        <label className={row}>
                            <span>同时测几个号</span>
                            <input type="number" min={1} max={16} className={input} value={form.concurrency}
                                onChange={e => setForm({ ...form, concurrency: Number(e.target.value) })} />
                        </label>
                        <div className="py-2 text-[11px] text-gray-500 leading-relaxed">
                            上次定时测活：{form.last_run_at ? timeAgo(form.last_run_at) : '还没跑过'}。<br />
                            连续失败达到次数会自动停用，原因写"自动测活失败"；之后测通会自动启用。
                            额度用完、限流（429）不算失败；手动停用、额度用完、403 停用的号不会被自动测活改动。
                        </div>
                    </div>
                )}
                <div className="flex justify-end gap-2 px-5 py-3 border-t border-gray-100 dark:border-base-200">
                    <button type="button" className="px-3 py-1.5 rounded-lg text-xs text-gray-600 hover:bg-gray-100 dark:hover:bg-base-200" onClick={onClose}>取消</button>
                    <button type="button" className="px-3 py-1.5 rounded-lg text-xs font-semibold bg-blue-600 text-white hover:bg-blue-700 disabled:opacity-50" disabled={!form || saving} onClick={save}>保存</button>
                </div>
            </div>
            <div className="modal-backdrop bg-black/40" onClick={onClose}></div>
        </div>,
        document.body,
    );
}
