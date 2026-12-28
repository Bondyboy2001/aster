export const converters = {
  pymupdf4llm: "PyMuPDF4LLM",
  pdftotext: "pdftotext",
  pdfium: "PDFium",
};
export type Converter = keyof typeof converters;
