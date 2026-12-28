import { useState, type Dispatch, type SetStateAction } from 'react'
import { ArrowRight, Download, Phone, PlusCircle, Printer, Settings } from 'lucide-react'
import { formatCurrency } from '../../utils/formatters'
import { exportCustomerLedgerPDF } from '../../utils/pdfExport'
import { printLedgerStatement } from '../../utils/qzPrint'
import useSettingsStore from '../../store/settingsStore'
import toast from 'react-hot-toast'
import CustomerLedgerTable from './components/CustomerLedgerTable'
import type useQZPrinter from '../../hooks/useQZPrinter'

interface CustomerEditEntryForm {
  type: string
  amount: string
  description: string
}

interface CustomerLedgerPanelProps {
  ledgerData: CustomerLedgerData | null
  setLedgerData: Dispatch<SetStateAction<CustomerLedgerData | null>>
  qz: ReturnType<typeof useQZPrinter>
  setPayModal: (open: boolean) => void
  ledgerLoading: boolean
  setEditEntryModal: Dispatch<SetStateAction<CustomerLedgerRow | null>>
  setEditEntryForm: Dispatch<SetStateAction<CustomerEditEntryForm>>
  onDeleteEntry: (entryId: number) => void
  onViewInvoice: (invoiceId: number) => void
}

export default function CustomerLedgerPanel({
  ledgerData,
  setLedgerData,
  qz,
  setPayModal,
  ledgerLoading,
  setEditEntryModal,
  setEditEntryForm,
  onDeleteEntry,
  onViewInvoice
}: CustomerLedgerPanelProps) {
  const settings = useSettingsStore()
  const [directPrinting, setDirectPrinting] = useState(false)

  if (!ledgerData) return null

  const handleDirectPrint = async () => {
    if (!qz.selectedPrinter) {
      qz.setShowPrinterPicker(true)
      return
    }
    setDirectPrinting(true)
    try {
      const entries = ledgerData.entries ?? []
      const totalDebit = entries.filter((e) => e.id !== null).reduce((s, e) => s + Number(e.debit || 0), 0)
      const totalCredit = entries.filter((e) => e.id !== null).reduce((s, e) => s + Number(e.credit || 0), 0)
      await printLedgerStatement(
        {
          title: 'كشف حساب عميل',
          partyLabel: 'العميل',
          partyName: ledgerData.customer.name,
          partyPhone: ledgerData.customer.phone,
          partyAddress: ledgerData.customer.address,
          totalDebit,
          totalCredit,
          finalBalance: Number(ledgerData.balance || 0),
          balanceLabel: 'الرصيد المستحق',
          entries: entries.map((e) => ({
            date: e.date ?? null,
            description: e.description ?? '—',
            debit: e.debit,
            credit: e.credit,
            balance: e.balance,
          })),
        },
        {
          storeName: settings.storeName,
          storeLogo: settings.storeLogo,
          taxEnabled: settings.taxEnabled,
          taxRate: settings.taxRate,
        },
        qz.selectedPrinter,
        'A4',
      )
      toast.success('تمت الطباعة بنجاح')
    } catch (err) {
      const msg = typeof err === 'string' ? err : err instanceof Error ? err.message : 'فشلت عملية الطباعة'
      toast.error(`فشل الطباعة: ${msg}`)
    } finally {
      setDirectPrinting(false)
    }
  }

  return (
    <div className="split-detail">
      {/* رأس كشف الحساب */}
      <div className="ledger-header">
        <div className="ledger-header-title">
          <button className="btn btn-ghost btn-icon" onClick={() => setLedgerData(null)}>
            <ArrowRight size={18} />
          </button>
          <div style={{ flex: 1, minWidth: 0 }}>
            <h2 style={{ fontSize: '1.1rem', fontWeight: 700, margin: 0, wordBreak: 'break-word' }}>
              كشف حساب — {ledgerData.customer.name}
            </h2>
            {ledgerData.customer.phone && (
              <span style={{ fontSize: '0.8rem', color: 'var(--text-muted)' }}>
                <Phone size={11} style={{ verticalAlign: 'middle' }} /> {ledgerData.customer.phone}
              </span>
            )}
          </div>
        </div>

        <div className="ledger-header-actions">
          {/* الرصيد الإجمالي */}
          <div className="ledger-balance" style={{
            background: ledgerData.balance > 0 ? 'rgba(239,68,68,.08)' : 'rgba(34,197,94,.08)',
            border: `1px solid ${ledgerData.balance > 0 ? '#fca5a5' : '#86efac'}`,
            borderRadius: 'var(--radius)', padding: '0.4rem 0.9rem', textAlign: 'center',
          }}>
            <div style={{ fontSize: '0.7rem', color: 'var(--text-muted)', marginBottom: '0.1rem' }}>الرصيد المستحق</div>
            <div style={{ fontSize: '1.1rem', fontWeight: 800, color: ledgerData.balance > 0 ? 'var(--danger)' : 'var(--primary)' }}>
              {formatCurrency(Math.abs(ledgerData.balance))}
            </div>
          </div>

          <div style={{ display: 'flex', gap: '0.4rem', flexWrap: 'wrap', alignItems: 'center' }}>
            <button className="btn btn-primary btn-sm" style={{ padding: '0.4rem 0.8rem', justifyContent: 'center' }} onClick={() => setPayModal(true)}>
              <PlusCircle size={15} /> تسجيل دفعة
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              style={{ padding: '0.4rem 0.8rem', justifyContent: 'center' }}
              disabled={directPrinting || ledgerLoading}
              onClick={() => void handleDirectPrint()}
              title="طباعة مباشرة عبر محرك النظام"
            >
              {directPrinting ? <span className="spinner" style={{ width: 14, height: 14 }} /> : <Printer size={15} />}
              {directPrinting ? 'جاري…' : 'طباعة الكشف'}
            </button>
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              style={{ padding: '0.4rem 0.7rem' }}
              onClick={() => void exportCustomerLedgerPDF(ledgerData.customer.id)}
              title="تصدير كشف الحساب بصيغة PDF"
            >
              <Download size={15} /> PDF
            </button>
            <button
              type="button"
              className="btn btn-ghost btn-icon"
              onClick={() => qz.setShowPrinterPicker(true)}
              title="اختيار الطابعة"
            >
              <Settings size={15} />
            </button>
          </div>
        </div>
      </div>

      {/* جدول كشف الحساب */}
      <CustomerLedgerTable
        ledgerLoading={ledgerLoading}
        ledgerData={ledgerData}
        setEditEntryModal={setEditEntryModal}
        setEditEntryForm={setEditEntryForm}
        onDeleteEntry={onDeleteEntry}
        onViewInvoice={onViewInvoice}
      />
    </div>
  )
}
