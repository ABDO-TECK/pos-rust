import { useState, type FormEvent } from 'react'
import {
  CheckCircle2,
  Circle,
  Eye,
  EyeOff,
  LogOut,
  Moon,
  ShieldAlert,
  Sun,
} from 'lucide-react'
import toast from 'react-hot-toast'
import { updateUser } from '../../api/endpoints'
import useAuthStore from '../../store/authStore'
import useThemeStore from '../../store/themeStore'
import { extractApiError } from '../../utils/apiError'
import styles from '../../pages/Login.module.css'

export default function ForcePasswordChangeModal() {
  const { user, logout, requireReauthentication } = useAuthStore()
  const themeMode = useThemeStore((s) => s.mode)
  const toggleTheme = useThemeStore((s) => s.toggle)

  const [currentPassword, setCurrentPassword] = useState('')
  const [password, setPassword] = useState('')
  const [confirmPassword, setConfirmPassword] = useState('')
  const [showCurrent, setShowCurrent] = useState(false)
  const [showNew, setShowNew] = useState(false)
  const [showConfirm, setShowConfirm] = useState(false)
  const [loading, setLoading] = useState(false)
  const [errorMessage, setErrorMessage] = useState<string | null>(null)

  if (!user || user.force_password_change !== 1) {
    return null
  }

  const hasMinLength = password.length >= 8
  const hasLetter = /[A-Za-z\u0600-\u06ff]/.test(password)
  const hasDigit = /\d/.test(password)
  const passwordsMatch = password.length > 0 && password === confirmPassword
  const allRulesMet = hasMinLength && hasLetter && hasDigit && passwordsMatch

  const handleSubmit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault()
    setErrorMessage(null)

    if (!currentPassword.trim()) {
      setErrorMessage('يرجى إدخال كلمة المرور المؤقتة الحالية')
      return
    }
    if (!hasMinLength || !hasLetter || !hasDigit) {
      setErrorMessage('كلمة المرور الجديدة يجب أن تحتوي على 8 أحرف وحرف واحد ورقم واحد على الأقل')
      return
    }
    if (!passwordsMatch) {
      setErrorMessage('تأكيد كلمة المرور غير مطابق لكلمة المرور الجديدة')
      return
    }

    setLoading(true)
    try {
      const response = await updateUser(user.id, {
        name: user.name,
        email: user.email,
        password,
        current_password: currentPassword,
      })

      const body = response.data as unknown as { requires_reauthentication?: boolean }
      if (body?.requires_reauthentication !== false) {
        sessionStorage.removeItem('fpc_reload')
        toast.success('تم تغيير كلمة المرور بنجاح. سجّل الدخول بكلمة المرور الجديدة')
        await requireReauthentication()
      }
    } catch (err: unknown) {
      setErrorMessage(extractApiError(err, 'تعذر تغيير كلمة المرور، تحقق من البيانات وحاول مرة أخرى'))
    } finally {
      setLoading(false)
    }
  }

  const handleLogout = async () => {
    setLoading(true)
    try {
      await logout()
    } finally {
      setLoading(false)
    }
  }

  const renderRule = (met: boolean, label: string) => (
    <div
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: '0.45rem',
        fontSize: '0.82rem',
        color: met ? 'var(--primary-d)' : 'var(--text-muted)',
      }}
    >
      {met ? (
        <CheckCircle2 size={15} color="var(--primary)" />
      ) : (
        <Circle size={15} color="var(--text-muted)" />
      )}
      <span>{label}</span>
    </div>
  )

  return (
    <div className={styles.page} dir="rtl" style={{ padding: '1rem' }}>
      <button
        type="button"
        className={`${styles.themeToggle} no-drag`}
        onClick={toggleTheme}
        aria-label={themeMode === 'dark' ? 'الوضع الفاتح' : 'الوضع الداكن'}
        title={themeMode === 'dark' ? 'الوضع الفاتح' : 'الوضع الداكن'}
      >
        {themeMode === 'dark' ? <Sun size={20} /> : <Moon size={20} />}
      </button>

      <div
        className="card no-drag"
        style={{
          width: '100%',
          maxWidth: '440px',
          padding: '2rem',
          background: 'var(--surface)',
          border: '1px solid var(--border)',
          borderRadius: 'calc(var(--radius) * 1.5)',
          boxShadow: 'var(--shadow-md)',
        }}
      >
        <div style={{ textAlign: 'center', marginBottom: '1.5rem' }}>
          <div
            style={{
              width: '56px',
              height: '56px',
              borderRadius: '14px',
              background: 'rgba(239, 68, 68, 0.12)',
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'center',
              margin: '0 auto 0.9rem',
            }}
          >
            <ShieldAlert size={30} color="var(--danger)" />
          </div>
          <h1 style={{ fontSize: '1.3rem', fontWeight: 700, margin: '0 0 0.4rem', color: 'var(--text)' }}>
            تغيير كلمة المرور إلزامي
          </h1>
          <p style={{ color: 'var(--text-muted)', fontSize: '0.88rem', margin: 0, lineHeight: 1.6 }}>
            لأسباب أمنية، أدخل كلمة المرور المؤقتة الحالية ثم اختر كلمة مرور قوية جديدة للمتابعة.
          </p>
        </div>

        <div
          style={{
            display: 'flex',
            justifyContent: 'space-between',
            alignItems: 'center',
            gap: '0.5rem',
            padding: '0.65rem 0.85rem',
            marginBottom: '1.15rem',
            borderRadius: 'var(--radius)',
            background: 'var(--bg)',
            border: '1px solid var(--border)',
            fontSize: '0.84rem',
          }}
        >
          <span style={{ fontWeight: 600, color: 'var(--text)' }}>{user.name}</span>
          <span dir="ltr" style={{ color: 'var(--text-muted)' }}>
            {user.email}
          </span>
        </div>

        {errorMessage && (
          <div
            role="alert"
            style={{
              padding: '0.7rem 0.9rem',
              marginBottom: '1rem',
              borderRadius: 'var(--radius)',
              background: 'rgba(239, 68, 68, 0.12)',
              border: '1px solid rgba(239, 68, 68, 0.35)',
              color: 'var(--danger)',
              fontSize: '0.85rem',
              lineHeight: 1.5,
            }}
          >
            {errorMessage}
          </div>
        )}

        <form onSubmit={handleSubmit} style={{ display: 'flex', flexDirection: 'column', gap: '0.95rem' }}>
          <div>
            <label
              htmlFor="forced-current-password"
              style={{ fontSize: '0.85rem', fontWeight: 600, display: 'block', marginBottom: '0.35rem' }}
            >
              كلمة المرور المؤقتة الحالية
            </label>
            <div style={{ position: 'relative' }}>
              <input
                id="forced-current-password"
                type={showCurrent ? 'text' : 'password'}
                className="input"
                value={currentPassword}
                onChange={(event) => setCurrentPassword(event.target.value)}
                autoComplete="current-password"
                placeholder="أدخل كلمة المرور المؤقتة"
                required
                disabled={loading}
                style={{ paddingLeft: '2.5rem' }}
              />
              <button
                type="button"
                onClick={() => setShowCurrent((v) => !v)}
                aria-label={showCurrent ? 'إخفاء كلمة المرور' : 'إظهار كلمة المرور'}
                style={{
                  position: 'absolute',
                  top: '50%',
                  left: '0.75rem',
                  transform: 'translateY(-50%)',
                  background: 'none',
                  border: 'none',
                  color: 'var(--text-muted)',
                  cursor: 'pointer',
                  padding: 0,
                }}
              >
                {showCurrent ? <EyeOff size={18} /> : <Eye size={18} />}
              </button>
            </div>
          </div>

          <div>
            <label
              htmlFor="forced-new-password"
              style={{ fontSize: '0.85rem', fontWeight: 600, display: 'block', marginBottom: '0.35rem' }}
            >
              كلمة المرور الجديدة
            </label>
            <div style={{ position: 'relative' }}>
              <input
                id="forced-new-password"
                type={showNew ? 'text' : 'password'}
                className="input"
                value={password}
                onChange={(event) => setPassword(event.target.value)}
                autoComplete="new-password"
                placeholder="••••••••"
                required
                minLength={8}
                disabled={loading}
                style={{ paddingLeft: '2.5rem' }}
              />
              <button
                type="button"
                onClick={() => setShowNew((v) => !v)}
                aria-label={showNew ? 'إخفاء كلمة المرور' : 'إظهار كلمة المرور'}
                style={{
                  position: 'absolute',
                  top: '50%',
                  left: '0.75rem',
                  transform: 'translateY(-50%)',
                  background: 'none',
                  border: 'none',
                  color: 'var(--text-muted)',
                  cursor: 'pointer',
                  padding: 0,
                }}
              >
                {showNew ? <EyeOff size={18} /> : <Eye size={18} />}
              </button>
            </div>
          </div>

          <div>
            <label
              htmlFor="forced-confirm-password"
              style={{ fontSize: '0.85rem', fontWeight: 600, display: 'block', marginBottom: '0.35rem' }}
            >
              تأكيد كلمة المرور الجديدة
            </label>
            <div style={{ position: 'relative' }}>
              <input
                id="forced-confirm-password"
                type={showConfirm ? 'text' : 'password'}
                className="input"
                value={confirmPassword}
                onChange={(event) => setConfirmPassword(event.target.value)}
                autoComplete="new-password"
                placeholder="••••••••"
                required
                minLength={8}
                disabled={loading}
                style={{ paddingLeft: '2.5rem' }}
              />
              <button
                type="button"
                onClick={() => setShowConfirm((v) => !v)}
                aria-label={showConfirm ? 'إخفاء كلمة المرور' : 'إظهار كلمة المرور'}
                style={{
                  position: 'absolute',
                  top: '50%',
                  left: '0.75rem',
                  transform: 'translateY(-50%)',
                  background: 'none',
                  border: 'none',
                  color: 'var(--text-muted)',
                  cursor: 'pointer',
                  padding: 0,
                }}
              >
                {showConfirm ? <EyeOff size={18} /> : <Eye size={18} />}
              </button>
            </div>
          </div>

          <div
            style={{
              display: 'grid',
              gap: '0.35rem',
              padding: '0.7rem 0.85rem',
              borderRadius: 'var(--radius)',
              background: 'var(--bg)',
              border: '1px solid var(--border)',
            }}
          >
            {renderRule(hasMinLength, '8 أحرف على الأقل')}
            {renderRule(hasLetter, 'تحتوي على حرف واحد على الأقل (عربي أو إنجليزي)')}
            {renderRule(hasDigit, 'تحتوي على رقم واحد على الأقل')}
            {renderRule(passwordsMatch, 'تطابق تأكيد كلمة المرور')}
          </div>

          <button
            type="submit"
            className="btn btn-primary btn-lg"
            style={{ width: '100%', justifyContent: 'center', marginTop: '0.25rem' }}
            disabled={loading || !allRulesMet || !currentPassword}
          >
            {loading ? <span className="spinner" /> : 'تحديث كلمة المرور والمتابعة'}
          </button>

          <button
            type="button"
            className="btn btn-ghost"
            style={{ width: '100%', justifyContent: 'center', gap: '0.4rem' }}
            onClick={handleLogout}
            disabled={loading}
          >
            <LogOut size={16} />
            تسجيل الخروج والعودة لتسجيل الدخول
          </button>
        </form>
      </div>
    </div>
  )
}
