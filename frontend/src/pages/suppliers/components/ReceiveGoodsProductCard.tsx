import { formatCurrency, formatNumber } from '../../../utils/formatters'

interface ReceiveGoodsProductCardProps {
  product: Product
  onAdd: () => void
}

export default function ReceiveGoodsProductCard({ product, onAdd }: ReceiveGoodsProductCardProps) {
  const isOutOfStock = product.quantity <= 0
  const isLowStock = product.quantity <= (product.low_stock_threshold ?? 0) && product.quantity > 0
  const unitType = product.unit_type ?? (Number(product.sell_by_weight) === 1 ? 'weight' : 'piece')
  const isByWeight = unitType === 'weight'
  const isByLiter = unitType === 'liter'
  const isByPiece = unitType === 'piece'
  const upb = Number(product.units_per_box) || 1
  const displayPrice = Number(product.cost) > 0 ? product.cost : product.price
  const stateClass = isLowStock ? 'product-card--low' : isOutOfStock ? 'product-card--out' : ''

  return (
    <button
      type="button"
      onMouseDown={(e) => e.preventDefault()}
      onClick={onAdd}
      className={`product-card ${stateClass}`}
      title={`${product.name} — ${formatCurrency(displayPrice)}`}
    >
      <div className="product-card__name">
        {product.name}
      </div>
      <div className="product-card__footer">
        <div className="product-card__badges">
          {isByWeight && (
            <span className="badge badge-green" style={{ fontSize: '0.6rem', padding: '0.08rem 0.32rem' }}>وزن</span>
          )}
          {isByLiter && (
            <span className="badge badge-green" style={{ fontSize: '0.6rem', padding: '0.08rem 0.32rem' }}>لتر</span>
          )}
          {upb > 1 && isByPiece && (
            <span className="badge badge-blue" style={{ fontSize: '0.6rem', padding: '0.08rem 0.32rem' }}>
              صندوق ({formatNumber(upb)})
            </span>
          )}
          {(product.sizes || []).length > 0 && (
            <span className="badge badge-blue" style={{ fontSize: '0.6rem', padding: '0.08rem 0.32rem' }}>
              مقاسات ({formatNumber((product.sizes || []).length)})
            </span>
          )}
          {isOutOfStock && <span className="badge badge-red" style={{ fontSize: '0.6rem', padding: '0.08rem 0.32rem' }}>نفد</span>}
          {isLowStock && <span className="badge badge-yellow" style={{ fontSize: '0.6rem', padding: '0.08rem 0.32rem' }}>منخفض</span>}
        </div>
        <span className="product-card__price" style={{ color: 'var(--secondary)' }}>
          {formatCurrency(displayPrice)}
        </span>
      </div>
    </button>
  )
}
