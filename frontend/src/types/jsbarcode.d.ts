declare module 'jsbarcode' {
  interface JsBarcodeOptions {
    format?: string;
    width?: number;
    height?: number;
    displayValue?: boolean;
    fontSize?: number;
    margin?: number;
    xmlDocument?: Document;
    lineColor?: string;
    background?: string;
  }

  function JsBarcode(
    element: Element | string,
    data: string,
    options?: JsBarcodeOptions,
  ): void;

  export default JsBarcode;
}
