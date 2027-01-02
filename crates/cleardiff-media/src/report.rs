//! Self-contained, print-friendly, localized single-file HTML report generator for
//! ClearDiff image comparisons, with full XSS escaping and RTL support.

use std::fmt::Write as _;

use crate::{ImageCompareResult, ImageMetaDto, ImageMetadataCompareResult};

#[derive(Debug, Clone, Copy)]
struct ImageReportLabels {
    html_lang: &'static str,
    html_dir: &'static str,
    title: &'static str,
    subtitle_left: &'static str,
    subtitle_right: &'static str,
    status_identical: &'static str,
    status_different: &'static str,
    metric_status: &'static str,
    metric_dimensions: &'static str,
    metric_mismatched: &'static str,
    metric_ssim: &'static str,
    metric_psnr: &'static str,
    metric_max_delta: &'static str,
    metric_diff_bbox: &'static str,
    metric_replaced_colors: &'static str,
    dim_same: &'static str,
    dim_diff: &'static str,
    none_label: &'static str,
    na_label: &'static str,
    infinite_label: &'static str,
    pixels_unit: &'static str,
    section_visual: &'static str,
    card_left: &'static str,
    card_right: &'static str,
    card_diff: &'static str,
    zoom_hint: &'static str,
    no_preview: &'static str,
    frame_label: &'static str,
    section_metadata: &'static str,
    meta_diff_count: &'static str,
    col_field: &'static str,
    col_left: &'static str,
    col_right: &'static str,
    col_status: &'static str,
    group_basic: &'static str,
    group_exif: &'static str,
    row_same: &'static str,
    row_diff: &'static str,
    field_dimensions: &'static str,
    field_format: &'static str,
    field_color_type: &'static str,
    field_bits_per_pixel: &'static str,
    field_has_alpha: &'static str,
    field_file_size: &'static str,
    field_sha256: &'static str,
    footer_note: &'static str,
}

impl ImageReportLabels {
    fn for_locale(raw_locale: &str) -> Self {
        match cleardiff_core::resolve_report_locale(raw_locale) {
            "zh-CN" => Self {
                html_lang: "zh-CN",
                html_dir: "ltr",
                title: "ClearDiff 图片对比报告",
                subtitle_left: "左侧",
                subtitle_right: "右侧",
                status_identical: "完全一致",
                status_different: "存在差异",
                metric_status: "对比结果",
                metric_dimensions: "图片尺寸",
                metric_mismatched: "差异像素",
                metric_ssim: "感知相似度 (SSIM)",
                metric_psnr: "峰值信噪比 (PSNR)",
                metric_max_delta: "最大通道差值",
                metric_diff_bbox: "差异包围盒",
                metric_replaced_colors: "已忽略替换色",
                dim_same: "尺寸一致",
                dim_diff: "尺寸不同",
                none_label: "无",
                na_label: "—",
                infinite_label: "无损一致",
                pixels_unit: "像素",
                section_visual: "视觉对比预览",
                card_left: "左侧原图",
                card_right: "右侧原图",
                card_diff: "差异叠加图",
                zoom_hint: "点击图片放大查看",
                no_preview: "未内嵌预览图",
                frame_label: "帧",
                section_metadata: "元数据与 EXIF 对比",
                meta_diff_count: "项差异",
                col_field: "字段 / 标签",
                col_left: "左侧值",
                col_right: "右侧值",
                col_status: "状态",
                group_basic: "基础",
                group_exif: "EXIF",
                row_same: "一致",
                row_diff: "差异",
                field_dimensions: "尺寸",
                field_format: "格式",
                field_color_type: "色彩类型",
                field_bits_per_pixel: "每像素位数",
                field_has_alpha: "透明通道",
                field_file_size: "文件大小",
                field_sha256: "SHA-256",
                footer_note: "由 ClearDiff 生成 · 单文件离线视觉对比报告",
            },
            "zh-TW" => Self {
                html_lang: "zh-Hant",
                html_dir: "ltr",
                title: "ClearDiff 圖片比對報告",
                subtitle_left: "左側",
                subtitle_right: "右側",
                status_identical: "完全一致",
                status_different: "存在差異",
                metric_status: "比對結果",
                metric_dimensions: "圖片尺寸",
                metric_mismatched: "差異像素",
                metric_ssim: "感知相似度 (SSIM)",
                metric_psnr: "峰值訊噪比 (PSNR)",
                metric_max_delta: "最大通道差值",
                metric_diff_bbox: "差異邊界框",
                metric_replaced_colors: "已忽略替換色",
                dim_same: "尺寸一致",
                dim_diff: "尺寸不同",
                none_label: "無",
                na_label: "—",
                infinite_label: "無損一致",
                pixels_unit: "像素",
                section_visual: "視覺比對預覽",
                card_left: "左側原圖",
                card_right: "右側原圖",
                card_diff: "差異疊加圖",
                zoom_hint: "點擊圖片放大檢視",
                no_preview: "未內嵌預覽圖",
                frame_label: "影格",
                section_metadata: "中繼資料與 EXIF 比對",
                meta_diff_count: "項差異",
                col_field: "欄位 / 標籤",
                col_left: "左側值",
                col_right: "右側值",
                col_status: "狀態",
                group_basic: "基本",
                group_exif: "EXIF",
                row_same: "一致",
                row_diff: "差異",
                field_dimensions: "尺寸",
                field_format: "格式",
                field_color_type: "色彩類型",
                field_bits_per_pixel: "每像素位元數",
                field_has_alpha: "透明通道",
                field_file_size: "檔案大小",
                field_sha256: "SHA-256",
                footer_note: "由 ClearDiff 產生 · 單檔離線視覺比對報告",
            },
            "ja-JP" => Self {
                html_lang: "ja",
                html_dir: "ltr",
                title: "ClearDiff 画像比較レポート",
                subtitle_left: "左",
                subtitle_right: "右",
                status_identical: "完全一致",
                status_different: "差分あり",
                metric_status: "比較ステータス",
                metric_dimensions: "画像サイズ",
                metric_mismatched: "不一致ピクセル",
                metric_ssim: "知覚類似度 (SSIM)",
                metric_psnr: "ピーク信号対雑音比 (PSNR)",
                metric_max_delta: "最大チャンネル差",
                metric_diff_bbox: "差分バウンディングボックス",
                metric_replaced_colors: "無視した置換色",
                dim_same: "同一サイズ",
                dim_diff: "サイズ不一致",
                none_label: "なし",
                na_label: "—",
                infinite_label: "完全一致",
                pixels_unit: "px",
                section_visual: "ビジュアル比較",
                card_left: "左画像",
                card_right: "右画像",
                card_diff: "差分オーバーレイ",
                zoom_hint: "画像をクリックして拡大",
                no_preview: "プレビュー未埋め込み",
                frame_label: "フレーム",
                section_metadata: "メタデータと EXIF 比較",
                meta_diff_count: "件の差分",
                col_field: "項目 / タグ",
                col_left: "左の値",
                col_right: "右の値",
                col_status: "状態",
                group_basic: "基本",
                group_exif: "EXIF",
                row_same: "一致",
                row_diff: "差分",
                field_dimensions: "サイズ",
                field_format: "形式",
                field_color_type: "カラータイプ",
                field_bits_per_pixel: "ビット深度",
                field_has_alpha: "アルファチャンネル",
                field_file_size: "ファイルサイズ",
                field_sha256: "SHA-256",
                footer_note: "ClearDiff により生成 · スタンドアロン画像比較レポート",
            },
            "ko-KR" => Self {
                html_lang: "ko",
                html_dir: "ltr",
                title: "ClearDiff 이미지 비교 보고서",
                subtitle_left: "왼쪽",
                subtitle_right: "오른쪽",
                status_identical: "동일함",
                status_different: "차이 있음",
                metric_status: "비교 결과",
                metric_dimensions: "이미지 크기",
                metric_mismatched: "불일치 픽셀",
                metric_ssim: "지각 유사도 (SSIM)",
                metric_psnr: "최대 신호 대 잡음비 (PSNR)",
                metric_max_delta: "최대 채널 편차",
                metric_diff_bbox: "차이 경계 상자",
                metric_replaced_colors: "무시된 대체 색상",
                dim_same: "크기 동일",
                dim_diff: "크기 다름",
                none_label: "없음",
                na_label: "—",
                infinite_label: "무손실 동일",
                pixels_unit: "px",
                section_visual: "시각 비교 미리보기",
                card_left: "왼쪽 이미지",
                card_right: "오른쪽 이미지",
                card_diff: "차이 오버레이",
                zoom_hint: "이미지를 클릭하여 확대",
                no_preview: "미리보기 포함되지 않음",
                frame_label: "프레임",
                section_metadata: "메타데이터 및 EXIF 비교",
                meta_diff_count: "개 차이",
                col_field: "필드 / 태그",
                col_left: "왼쪽 값",
                col_right: "오른쪽 값",
                col_status: "상태",
                group_basic: "기본",
                group_exif: "EXIF",
                row_same: "동일",
                row_diff: "다름",
                field_dimensions: "크기",
                field_format: "형식",
                field_color_type: "색상 유형",
                field_bits_per_pixel: "픽셀당 비트",
                field_has_alpha: "알파 채널",
                field_file_size: "파일 크기",
                field_sha256: "SHA-256",
                footer_note: "ClearDiff로 생성됨 · 독립 실행형 이미지 비교 보고서",
            },
            "de-DE" => Self {
                html_lang: "de",
                html_dir: "ltr",
                title: "ClearDiff Bildvergleichsbericht",
                subtitle_left: "Links",
                subtitle_right: "Rechts",
                status_identical: "Identisch",
                status_different: "Unterschiedlich",
                metric_status: "Status",
                metric_dimensions: "Abmessungen",
                metric_mismatched: "Abweichende Pixel",
                metric_ssim: "Ähnlichkeit (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "Max. Kanalabweichung",
                metric_diff_bbox: "Differenz-Begrenzungsrahmen",
                metric_replaced_colors: "Ignorierte Ersatzfarben",
                dim_same: "Gleiche Größe",
                dim_diff: "Abweichende Größe",
                none_label: "Keine",
                na_label: "—",
                infinite_label: "Verlustfrei identisch",
                pixels_unit: "Px",
                section_visual: "Visueller Vergleich",
                card_left: "Linkes Bild",
                card_right: "Rechtes Bild",
                card_diff: "Differenz-Overlay",
                zoom_hint: "Zum Vergrößern auf Bild klicken",
                no_preview: "Vorschau nicht eingebettet",
                frame_label: "Frame",
                section_metadata: "Metadaten- & EXIF-Vergleich",
                meta_diff_count: "Unterschiede",
                col_field: "Feld / Tag",
                col_left: "Links",
                col_right: "Rechts",
                col_status: "Status",
                group_basic: "Basis",
                group_exif: "EXIF",
                row_same: "Identisch",
                row_diff: "Abweichend",
                field_dimensions: "Abmessungen",
                field_format: "Format",
                field_color_type: "Farbtyp",
                field_bits_per_pixel: "Bits pro Pixel",
                field_has_alpha: "Alphakanal",
                field_file_size: "Dateigröße",
                field_sha256: "SHA-256",
                footer_note: "Erstellt mit ClearDiff · Eigenständiger Bildvergleichsbericht",
            },
            "fr-FR" => Self {
                html_lang: "fr",
                html_dir: "ltr",
                title: "Rapport de comparaison d’images — ClearDiff",
                subtitle_left: "Gauche",
                subtitle_right: "Droite",
                status_identical: "Identique",
                status_different: "Différent",
                metric_status: "Statut",
                metric_dimensions: "Dimensions",
                metric_mismatched: "Pixels différents",
                metric_ssim: "Similarité (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "Écart maximal par canal",
                metric_diff_bbox: "Zone englobante des différences",
                metric_replaced_colors: "Couleurs remplacées ignorées",
                dim_same: "Mêmes dimensions",
                dim_diff: "Dimensions différentes",
                none_label: "Aucun",
                na_label: "—",
                infinite_label: "Identique sans perte",
                pixels_unit: "px",
                section_visual: "Aperçu visuel",
                card_left: "Image gauche",
                card_right: "Image droite",
                card_diff: "Calque des différences",
                zoom_hint: "Cliquer sur l’image pour zoomer",
                no_preview: "Aperçu non intégré",
                frame_label: "Image",
                section_metadata: "Comparaison des métadonnées et EXIF",
                meta_diff_count: "différences",
                col_field: "Champ / Balise",
                col_left: "Gauche",
                col_right: "Droite",
                col_status: "Statut",
                group_basic: "Base",
                group_exif: "EXIF",
                row_same: "Identique",
                row_diff: "Différent",
                field_dimensions: "Dimensions",
                field_format: "Format",
                field_color_type: "Type de couleur",
                field_bits_per_pixel: "Bits par pixel",
                field_has_alpha: "Canal alpha",
                field_file_size: "Taille du fichier",
                field_sha256: "SHA-256",
                footer_note: "Généré par ClearDiff · Rapport autonome de comparaison d’images",
            },
            "es-ES" => Self {
                html_lang: "es",
                html_dir: "ltr",
                title: "Informe de comparación de imágenes — ClearDiff",
                subtitle_left: "Izquierda",
                subtitle_right: "Derecha",
                status_identical: "Idénticas",
                status_different: "Diferentes",
                metric_status: "Estado",
                metric_dimensions: "Dimensiones",
                metric_mismatched: "Píxeles distintos",
                metric_ssim: "Similitud (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "Delta máx. de canal",
                metric_diff_bbox: "Cuadro delimitador de diferencias",
                metric_replaced_colors: "Colores reemplazados ignorados",
                dim_same: "Mismas dimensiones",
                dim_diff: "Dimensiones distintas",
                none_label: "Ninguno",
                na_label: "—",
                infinite_label: "Idéntico sin pérdidas",
                pixels_unit: "px",
                section_visual: "Comparación visual",
                card_left: "Imagen izquierda",
                card_right: "Imagen derecha",
                card_diff: "Superposición de diferencias",
                zoom_hint: "Haz clic en la imagen para ampliar",
                no_preview: "Vista previa no incrustada",
                frame_label: "Fotograma",
                section_metadata: "Comparación de metadatos y EXIF",
                meta_diff_count: "diferencias",
                col_field: "Campo / Etiqueta",
                col_left: "Izquierda",
                col_right: "Derecha",
                col_status: "Estado",
                group_basic: "Básico",
                group_exif: "EXIF",
                row_same: "Igual",
                row_diff: "Diferente",
                field_dimensions: "Dimensiones",
                field_format: "Formato",
                field_color_type: "Tipo de color",
                field_bits_per_pixel: "Bits por píxel",
                field_has_alpha: "Canal alfa",
                field_file_size: "Tamaño del archivo",
                field_sha256: "SHA-256",
                footer_note: "Generado por ClearDiff · Informe autónomo de comparación visual",
            },
            "pt-BR" => Self {
                html_lang: "pt-BR",
                html_dir: "ltr",
                title: "Relatório de comparação de imagens — ClearDiff",
                subtitle_left: "Esquerda",
                subtitle_right: "Direita",
                status_identical: "Idênticas",
                status_different: "Diferentes",
                metric_status: "Status",
                metric_dimensions: "Dimensões",
                metric_mismatched: "Pixels divergentes",
                metric_ssim: "Similaridade (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "Delta máx. de canal",
                metric_diff_bbox: "Caixa delimitadora de diferenças",
                metric_replaced_colors: "Cores substituídas ignoradas",
                dim_same: "Mesmas dimensões",
                dim_diff: "Dimensões diferentes",
                none_label: "Nenhum",
                na_label: "—",
                infinite_label: "Idêntico sem perdas",
                pixels_unit: "px",
                section_visual: "Comparação visual",
                card_left: "Imagem esquerda",
                card_right: "Imagem direita",
                card_diff: "Sobreposição de diferenças",
                zoom_hint: "Clique na imagem para ampliar",
                no_preview: "Prévia não incorporada",
                frame_label: "Quadro",
                section_metadata: "Comparação de metadados e EXIF",
                meta_diff_count: "diferenças",
                col_field: "Campo / Tag",
                col_left: "Esquerda",
                col_right: "Direita",
                col_status: "Status",
                group_basic: "Básico",
                group_exif: "EXIF",
                row_same: "Igual",
                row_diff: "Diferente",
                field_dimensions: "Dimensões",
                field_format: "Formato",
                field_color_type: "Tipo de cor",
                field_bits_per_pixel: "Bits por pixel",
                field_has_alpha: "Canal alfa",
                field_file_size: "Tamanho do arquivo",
                field_sha256: "SHA-256",
                footer_note: "Gerado por ClearDiff · Relatório autônomo de comparação de imagens",
            },
            "ru-RU" => Self {
                html_lang: "ru",
                html_dir: "ltr",
                title: "Отчёт сравнения изображений — ClearDiff",
                subtitle_left: "Слева",
                subtitle_right: "Справа",
                status_identical: "Идентичны",
                status_different: "Есть различия",
                metric_status: "Статус",
                metric_dimensions: "Размеры",
                metric_mismatched: "Отличающиеся пиксели",
                metric_ssim: "Сходство (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "Макс. дельта канала",
                metric_diff_bbox: "Область различий",
                metric_replaced_colors: "Игнорируемые замены цветов",
                dim_same: "Одинаковые размеры",
                dim_diff: "Разные размеры",
                none_label: "Нет",
                na_label: "—",
                infinite_label: "Без потерь",
                pixels_unit: "пикс.",
                section_visual: "Визуальное сравнение",
                card_left: "Левое изображение",
                card_right: "Правое изображение",
                card_diff: "Карта различий",
                zoom_hint: "Нажмите на изображение для увеличения",
                no_preview: "Превью не встроено",
                frame_label: "Кадр",
                section_metadata: "Сравнение метаданных и EXIF",
                meta_diff_count: "отличий",
                col_field: "Поле / Тег",
                col_left: "Слева",
                col_right: "Справа",
                col_status: "Статус",
                group_basic: "Основные",
                group_exif: "EXIF",
                row_same: "Совпадает",
                row_diff: "Отличается",
                field_dimensions: "Размеры",
                field_format: "Формат",
                field_color_type: "Цветовая модель",
                field_bits_per_pixel: "Бит на пиксель",
                field_has_alpha: "Альфа-канал",
                field_file_size: "Размер файла",
                field_sha256: "SHA-256",
                footer_note: "Создано ClearDiff · Автономный отчёт сравнения изображений",
            },
            "ar-SA" => Self {
                html_lang: "ar",
                html_dir: "rtl",
                title: "تقرير مقارنة الصور — ClearDiff",
                subtitle_left: "اليسار",
                subtitle_right: "اليمين",
                status_identical: "متطابقتان",
                status_different: "توجد فروقات",
                metric_status: "الحالة",
                metric_dimensions: "الأبعاد",
                metric_mismatched: "البكسلات المختلفة",
                metric_ssim: "التشابه البصري (SSIM)",
                metric_psnr: "نسبة الإشارة إلى الضوضاء (PSNR)",
                metric_max_delta: "أقصى فرق للقناة",
                metric_diff_bbox: "إطار الفروقات",
                metric_replaced_colors: "الألوان المستبدلة المتجاهلة",
                dim_same: "نفس الأبعاد",
                dim_diff: "أبعاد مختلفة",
                none_label: "لا يوجد",
                na_label: "—",
                infinite_label: "تطابق تام",
                pixels_unit: "بكسل",
                section_visual: "المعاينة البصرية",
                card_left: "الصورة اليسرى",
                card_right: "الصورة اليمنى",
                card_diff: "طبقة الفروقات",
                zoom_hint: "انقر على الصورة للتكبير",
                no_preview: "المعاينة غير مضمّنة",
                frame_label: "إطار",
                section_metadata: "مقارنة البيانات الوصفية و EXIF",
                meta_diff_count: "فروقات",
                col_field: "الحقل / الوسم",
                col_left: "اليسار",
                col_right: "اليمين",
                col_status: "الحالة",
                group_basic: "أساسي",
                group_exif: "EXIF",
                row_same: "متطابق",
                row_diff: "مختلف",
                field_dimensions: "الأبعاد",
                field_format: "التنسيق",
                field_color_type: "نوع اللون",
                field_bits_per_pixel: "بت لكل بكسل",
                field_has_alpha: "قناة ألفا",
                field_file_size: "حجم الملف",
                field_sha256: "SHA-256",
                footer_note: "تم الإنشاء بواسطة ClearDiff · تقرير مقارنة صور مستقل",
            },
            "hi-IN" => Self {
                html_lang: "hi",
                html_dir: "ltr",
                title: "ClearDiff छवि तुलना रिपोर्ट",
                subtitle_left: "बाएँ",
                subtitle_right: "दाएँ",
                status_identical: "समान",
                status_different: "भिन्न",
                metric_status: "स्थिति",
                metric_dimensions: "आयाम",
                metric_mismatched: "असमान पिक्सेल",
                metric_ssim: "संरचनात्मक समानता (SSIM)",
                metric_psnr: "पीक सिग्नल-टू-नॉइज़ (PSNR)",
                metric_max_delta: "अधिकतम चैनल अंतर",
                metric_diff_bbox: "अंतर सीमा बॉक्स",
                metric_replaced_colors: "अनदेखे प्रतिस्थापित रंग",
                dim_same: "समान आयाम",
                dim_diff: "भिन्न आयाम",
                none_label: "कोई नहीं",
                na_label: "—",
                infinite_label: "पूर्णतः समान",
                pixels_unit: "px",
                section_visual: "दृश्य तुलना",
                card_left: "बाईं छवि",
                card_right: "दाईं छवि",
                card_diff: "अंतर ओवरले",
                zoom_hint: "ज़ूम करने के लिए छवि पर क्लिक करें",
                no_preview: "पूर्वावलोकन एम्बेड नहीं है",
                frame_label: "फ़्रेम",
                section_metadata: "मेटाडेटा और EXIF तुलना",
                meta_diff_count: "अंतर",
                col_field: "फ़ील्ड / टैग",
                col_left: "बायाँ मान",
                col_right: "दायाँ मान",
                col_status: "स्थिति",
                group_basic: "बुनियादी",
                group_exif: "EXIF",
                row_same: "समान",
                row_diff: "भिन्न",
                field_dimensions: "आयाम",
                field_format: "प्रारूप",
                field_color_type: "रंग प्रकार",
                field_bits_per_pixel: "बिट्स प्रति पिक्सेल",
                field_has_alpha: "अल्फ़ा चैनल",
                field_file_size: "फ़ाइल आकार",
                field_sha256: "SHA-256",
                footer_note: "ClearDiff द्वारा निर्मित · एकल-फ़ाइल छवि तुलना रिपोर्ट",
            },
            "bn-BD" => Self {
                html_lang: "bn",
                html_dir: "ltr",
                title: "ClearDiff ছবির তুলনা প্রতিবেদন",
                subtitle_left: "বাম",
                subtitle_right: "ডান",
                status_identical: "অভিন্ন",
                status_different: "ভিন্ন",
                metric_status: "অবস্থা",
                metric_dimensions: "মাত্রা",
                metric_mismatched: "অমিল পিক্সেল",
                metric_ssim: "সাদৃশ্য সূচক (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "সর্বোচ্চ চ্যানেল পার্থক্য",
                metric_diff_bbox: "পার্থক্য সীমানা বক্স",
                metric_replaced_colors: "উপেক্ষিত প্রতিস্থাপিত রঙ",
                dim_same: "একই মাত্রা",
                dim_diff: "ভিন্ন মাত্রা",
                none_label: "নেই",
                na_label: "—",
                infinite_label: "সম্পূর্ণ অভিন্ন",
                pixels_unit: "px",
                section_visual: "দৃশ্যমান তুলনা",
                card_left: "বাম ছবি",
                card_right: "ডান ছবি",
                card_diff: "পার্থক্য ওভারলে",
                zoom_hint: "বড় করে দেখতে ছবিতে ক্লিক করুন",
                no_preview: "প্রিভিউ সংযুক্ত নয়",
                frame_label: "ফ্রেম",
                section_metadata: "মেটাডেটা এবং EXIF তুলনা",
                meta_diff_count: "টি পার্থক্য",
                col_field: "ক্ষেত্র / ট্যাগ",
                col_left: "বাম মান",
                col_right: "ডান মান",
                col_status: "অবস্থা",
                group_basic: "মৌলিক",
                group_exif: "EXIF",
                row_same: "অভিন্ন",
                row_diff: "ভিন্ন",
                field_dimensions: "মাত্রা",
                field_format: "ফরম্যাট",
                field_color_type: "রঙের ধরন",
                field_bits_per_pixel: "বিট প্রতি পিক্সেল",
                field_has_alpha: "আলফা চ্যানেল",
                field_file_size: "ফাইলের আকার",
                field_sha256: "SHA-256",
                footer_note: "ClearDiff দ্বারা তৈরি · একক-ফাইল ছবির তুলনা প্রতিবেদন",
            },
            "id-ID" => Self {
                html_lang: "id",
                html_dir: "ltr",
                title: "Laporan Perbandingan Gambar — ClearDiff",
                subtitle_left: "Kiri",
                subtitle_right: "Kanan",
                status_identical: "Identik",
                status_different: "Berbeda",
                metric_status: "Status",
                metric_dimensions: "Dimensi",
                metric_mismatched: "Piksel Berbeda",
                metric_ssim: "Kemiripan (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "Delta Kanal Maks.",
                metric_diff_bbox: "Kotak Batas Perbedaan",
                metric_replaced_colors: "Warna Pengganti Diabaikan",
                dim_same: "Dimensi sama",
                dim_diff: "Dimensi berbeda",
                none_label: "Tidak ada",
                na_label: "—",
                infinite_label: "Identik tanpa rugi",
                pixels_unit: "px",
                section_visual: "Perbandingan Visual",
                card_left: "Gambar Kiri",
                card_right: "Gambar Kanan",
                card_diff: "Hamparan Perbedaan",
                zoom_hint: "Klik gambar untuk memperbesar",
                no_preview: "Pratinjau tidak disematkan",
                frame_label: "Bingkai",
                section_metadata: "Perbandingan Metadata & EXIF",
                meta_diff_count: "perbedaan",
                col_field: "Bidang / Tag",
                col_left: "Kiri",
                col_right: "Kanan",
                col_status: "Status",
                group_basic: "Dasar",
                group_exif: "EXIF",
                row_same: "Sama",
                row_diff: "Berbeda",
                field_dimensions: "Dimensi",
                field_format: "Format",
                field_color_type: "Tipe Warna",
                field_bits_per_pixel: "Bit per Piksel",
                field_has_alpha: "Kanal Alfa",
                field_file_size: "Ukuran File",
                field_sha256: "SHA-256",
                footer_note: "Dibuat oleh ClearDiff · Laporan perbandingan gambar mandiri",
            },
            "it-IT" => Self {
                html_lang: "it",
                html_dir: "ltr",
                title: "Rapporto di confronto immagini — ClearDiff",
                subtitle_left: "Sinistra",
                subtitle_right: "Destra",
                status_identical: "Identiche",
                status_different: "Differenti",
                metric_status: "Stato",
                metric_dimensions: "Dimensioni",
                metric_mismatched: "Pixel differenti",
                metric_ssim: "Similarità (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "Delta max canale",
                metric_diff_bbox: "Riquadro delle differenze",
                metric_replaced_colors: "Colori sostituiti ignorati",
                dim_same: "Stesse dimensioni",
                dim_diff: "Dimensioni diverse",
                none_label: "Nessuno",
                na_label: "—",
                infinite_label: "Identiche senza perdita",
                pixels_unit: "px",
                section_visual: "Confronto visivo",
                card_left: "Immagine sinistra",
                card_right: "Immagine destra",
                card_diff: "Sovrapposizione differenze",
                zoom_hint: "Fai clic sull’immagine per ingrandire",
                no_preview: "Anteprima non incorporata",
                frame_label: "Fotogramma",
                section_metadata: "Confronto metadati ed EXIF",
                meta_diff_count: "differenze",
                col_field: "Campo / Tag",
                col_left: "Sinistra",
                col_right: "Destra",
                col_status: "Stato",
                group_basic: "Base",
                group_exif: "EXIF",
                row_same: "Identico",
                row_diff: "Differente",
                field_dimensions: "Dimensioni",
                field_format: "Formato",
                field_color_type: "Tipo di colore",
                field_bits_per_pixel: "Bit per pixel",
                field_has_alpha: "Canale alfa",
                field_file_size: "Dimensione file",
                field_sha256: "SHA-256",
                footer_note: "Generato da ClearDiff · Rapporto autonomo di confronto immagini",
            },
            "tr-TR" => Self {
                html_lang: "tr",
                html_dir: "ltr",
                title: "ClearDiff Görsel Karşılaştırma Raporu",
                subtitle_left: "Sol",
                subtitle_right: "Sağ",
                status_identical: "Aynı",
                status_different: "Farklı",
                metric_status: "Durum",
                metric_dimensions: "Boyutlar",
                metric_mismatched: "Uyuşmayan Pikseller",
                metric_ssim: "Algısal Benzerlik (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "Maks. Kanal Farkı",
                metric_diff_bbox: "Fark Sınırlayıcı Kutusu",
                metric_replaced_colors: "Yoksayılan Değiştirilmiş Renkler",
                dim_same: "Aynı boyut",
                dim_diff: "Farklı boyut",
                none_label: "Yok",
                na_label: "—",
                infinite_label: "Kayıpsız aynı",
                pixels_unit: "px",
                section_visual: "Görsel Karşılaştırma",
                card_left: "Sol Görsel",
                card_right: "Sağ Görsel",
                card_diff: "Fark Katmanı",
                zoom_hint: "Yakınlaştırmak için görsele tıklayın",
                no_preview: "Önizleme gömülü değil",
                frame_label: "Kare",
                section_metadata: "Üst Veri ve EXIF Karşılaştırması",
                meta_diff_count: "fark",
                col_field: "Alan / Etiket",
                col_left: "Sol",
                col_right: "Sağ",
                col_status: "Durum",
                group_basic: "Temel",
                group_exif: "EXIF",
                row_same: "Aynı",
                row_diff: "Farklı",
                field_dimensions: "Boyutlar",
                field_format: "Biçim",
                field_color_type: "Renk Türü",
                field_bits_per_pixel: "Piksel Başına Bit",
                field_has_alpha: "Alfa Kanalı",
                field_file_size: "Dosya Boyutu",
                field_sha256: "SHA-256",
                footer_note: "ClearDiff tarafından oluşturuldu · Bağımsız görsel karşılaştırma raporu",
            },
            "vi-VN" => Self {
                html_lang: "vi",
                html_dir: "ltr",
                title: "Báo cáo so sánh hình ảnh — ClearDiff",
                subtitle_left: "Trái",
                subtitle_right: "Phải",
                status_identical: "Giống hệt",
                status_different: "Có khác biệt",
                metric_status: "Trạng thái",
                metric_dimensions: "Kích thước",
                metric_mismatched: "Điểm ảnh khác biệt",
                metric_ssim: "Độ tương đồng (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "Độ lệch kênh tối đa",
                metric_diff_bbox: "Vùng bao khác biệt",
                metric_replaced_colors: "Màu thay thế đã bỏ qua",
                dim_same: "Cùng kích thước",
                dim_diff: "Khác kích thước",
                none_label: "Không có",
                na_label: "—",
                infinite_label: "Giống hệt không suy hao",
                pixels_unit: "px",
                section_visual: "Xem trước trực quan",
                card_left: "Ảnh bên trái",
                card_right: "Ảnh bên phải",
                card_diff: "Lớp phủ khác biệt",
                zoom_hint: "Nhấp vào ảnh để phóng to",
                no_preview: "Chưa nhúng ảnh xem trước",
                frame_label: "Khung hình",
                section_metadata: "So sánh siêu dữ liệu & EXIF",
                meta_diff_count: "khác biệt",
                col_field: "Trường / Thẻ",
                col_left: "Bên trái",
                col_right: "Bên phải",
                col_status: "Trạng thái",
                group_basic: "Cơ bản",
                group_exif: "EXIF",
                row_same: "Giống",
                row_diff: "Khác",
                field_dimensions: "Kích thước",
                field_format: "Định dạng",
                field_color_type: "Hệ màu",
                field_bits_per_pixel: "Bit mỗi điểm ảnh",
                field_has_alpha: "Kênh Alpha",
                field_file_size: "Dung lượng tệp",
                field_sha256: "SHA-256",
                footer_note: "Được tạo bởi ClearDiff · Báo cáo so sánh hình ảnh độc lập",
            },
            "nl-NL" => Self {
                html_lang: "nl",
                html_dir: "ltr",
                title: "ClearDiff Afbeeldingsvergelijkingsrapport",
                subtitle_left: "Links",
                subtitle_right: "Rechts",
                status_identical: "Identiek",
                status_different: "Verschillend",
                metric_status: "Status",
                metric_dimensions: "Afmetingen",
                metric_mismatched: "Afwijkende pixels",
                metric_ssim: "Gelijkenis (SSIM)",
                metric_psnr: "PSNR",
                metric_max_delta: "Max. kanaalverschil",
                metric_diff_bbox: "Verschil-begrenzingskader",
                metric_replaced_colors: "Genegeerde vervangingskleuren",
                dim_same: "Zelfde grootte",
                dim_diff: "Andere grootte",
                none_label: "Geen",
                na_label: "—",
                infinite_label: "Verliesvrij identiek",
                pixels_unit: "px",
                section_visual: "Visuele vergelijking",
                card_left: "Linker afbeelding",
                card_right: "Rechter afbeelding",
                card_diff: "Verschiloverlay",
                zoom_hint: "Klik op afbeelding om in te zoomen",
                no_preview: "Voorbeeld niet ingesloten",
                frame_label: "Frame",
                section_metadata: "Metadata- & EXIF-vergelijking",
                meta_diff_count: "verschillen",
                col_field: "Veld / Tag",
                col_left: "Links",
                col_right: "Rechts",
                col_status: "Status",
                group_basic: "Basis",
                group_exif: "EXIF",
                row_same: "Gelijk",
                row_diff: "Verschil",
                field_dimensions: "Afmetingen",
                field_format: "Formaat",
                field_color_type: "Kleurtype",
                field_bits_per_pixel: "Bits per pixel",
                field_has_alpha: "Alfakanaal",
                field_file_size: "Bestandsgrootte",
                field_sha256: "SHA-256",
                footer_note: "Gegenereerd door ClearDiff · Zelfstandig afbeeldingsrapport",
            },
            _ => Self {
                html_lang: "en",
                html_dir: "ltr",
                title: "ClearDiff Image Compare Report",
                subtitle_left: "Left",
                subtitle_right: "Right",
                status_identical: "Identical",
                status_different: "Different",
                metric_status: "Status",
                metric_dimensions: "Dimensions",
                metric_mismatched: "Mismatched Pixels",
                metric_ssim: "Perceptual SSIM",
                metric_psnr: "PSNR",
                metric_max_delta: "Max Channel Delta",
                metric_diff_bbox: "Diff Bounding Box",
                metric_replaced_colors: "Ignored Replaced Colors",
                dim_same: "Same dimensions",
                dim_diff: "Dimensions differ",
                none_label: "None",
                na_label: "—",
                infinite_label: "Lossless match",
                pixels_unit: "px",
                section_visual: "Visual Comparison",
                card_left: "Left Image",
                card_right: "Right Image",
                card_diff: "Diff Overlay",
                zoom_hint: "Click image to zoom",
                no_preview: "Preview not embedded",
                frame_label: "Frame",
                section_metadata: "Metadata & EXIF Comparison",
                meta_diff_count: "differences",
                col_field: "Field / Tag",
                col_left: "Left",
                col_right: "Right",
                col_status: "Status",
                group_basic: "Basic",
                group_exif: "EXIF",
                row_same: "Same",
                row_diff: "Diff",
                field_dimensions: "Dimensions",
                field_format: "Format",
                field_color_type: "Color Type",
                field_bits_per_pixel: "Bits per Pixel",
                field_has_alpha: "Alpha Channel",
                field_file_size: "File Size",
                field_sha256: "SHA-256",
                footer_note: "Generated by ClearDiff · Self-contained visual comparison report",
            },
        }
    }
}

pub(crate) fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn is_safe_image_data_url(url: &str) -> bool {
    const ALLOWED_PREFIXES: &[&str] = &[
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/jpg;base64,",
        "data:image/gif;base64,",
        "data:image/webp;base64,",
        "data:image/bmp;base64,",
        "data:image/x-icon;base64,",
        "data:image/svg+xml;base64,",
    ];
    let trimmed = url.trim();
    let Some(payload) = ALLOWED_PREFIXES
        .iter()
        .find_map(|prefix| trimmed.strip_prefix(prefix))
    else {
        return false;
    };
    !payload.is_empty()
        && payload.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'+' | b'/' | b'=' | b' ' | b'\n' | b'\r' | b'\t')
        })
}

fn extract_filename(path: &str) -> &str {
    path.rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or(path)
}

fn format_u64_grouped(n: u64) -> String {
    let digits = n.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + len / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn format_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.2} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn short_hash(sha256: &str) -> String {
    let prefix: String = sha256.chars().take(12).collect();
    if prefix.is_empty() {
        "—".to_string()
    } else {
        prefix
    }
}

fn localize_basic_field<'a>(lbl: &ImageReportLabels, key: &str, fallback: &'a str) -> &'a str {
    match key {
        "dimensions" => lbl.field_dimensions,
        "format" => lbl.field_format,
        "colorType" => lbl.field_color_type,
        "bitsPerPixel" => lbl.field_bits_per_pixel,
        "hasAlpha" => lbl.field_has_alpha,
        "fileSize" => lbl.field_file_size,
        "sha256" => lbl.field_sha256,
        _ => fallback,
    }
}

fn render_image_card(
    zoom_id: &str,
    card_title: &str,
    data_url: &str,
    alt_text: &str,
    path_display: &str,
    pills: &[String],
    lbl: &ImageReportLabels,
) -> String {
    let escaped_title = escape_html(card_title);
    let escaped_path = escape_html(path_display);
    let escaped_alt = escape_html(alt_text);
    let escaped_hint = escape_html(lbl.zoom_hint);

    let media_html = if is_safe_image_data_url(data_url) {
        let escaped_src = escape_html(data_url.trim());
        format!(
            "<input type=\"checkbox\" id=\"{zoom_id}\" class=\"zoom-toggle\" />\
             <label for=\"{zoom_id}\" class=\"img-stage\" title=\"{escaped_hint}\">\
             <img src=\"{escaped_src}\" alt=\"{escaped_alt}\" />\
             <span class=\"zoom-tip\">{escaped_hint}</span>\
             </label>"
        )
    } else {
        format!(
            "<div class=\"img-stage img-empty\"><span>{}</span></div>",
            escape_html(lbl.no_preview)
        )
    };

    let mut pills_html = String::new();
    for pill in pills {
        let _ = write!(pills_html, "<span class=\"pill\">{pill}</span>");
    }

    format!(
        "<article class=\"img-card\">\
         <div class=\"img-card-head\">\
           <div class=\"img-card-title\">{escaped_title}</div>\
           <div class=\"img-card-path mono\" title=\"{escaped_path}\">{escaped_path}</div>\
         </div>\
         {media_html}\
         <div class=\"img-card-meta\">{pills_html}</div>\
         </article>\n"
    )
}

fn build_side_pills(meta: &ImageMetaDto) -> Vec<String> {
    let mut pills = vec![
        escape_html(&meta.format),
        format!("{} × {}", meta.width, meta.height),
        escape_html(&meta.color_type),
        format_file_size(meta.file_size),
    ];
    if let Some(bit_depth) = meta.bit_depth {
        pills.push(format!("{bit_depth}-bit"));
    }
    if let Some(ref icc) = meta.icc_profile {
        pills.push(format!("ICC: {}", escape_html(icc)));
    }
    if !meta.sha256.is_empty() {
        let full = escape_html(&meta.sha256);
        let short = escape_html(&short_hash(&meta.sha256));
        pills.push(format!("<span class=\"mono\" title=\"{full}\">SHA-256: {short}</span>"));
    }
    pills
}

/// Exports a self-contained single-file HTML report for an image comparison using `"auto"`
/// OS/environment locale detection (falling back to English).
pub fn export_image_diff_html(
    result: &ImageCompareResult,
    metadata: Option<&ImageMetadataCompareResult>,
) -> String {
    export_image_diff_html_localized(result, metadata, "auto")
}

/// Exports a polished, print-friendly, self-contained single-file localized HTML report
/// embedding comparison quality metrics (SSIM, PSNR, pixel mismatch, bounding box, replaced
/// colors), side-by-side embedded image cards with CSS click-to-zoom lightbox, and an optional
/// metadata & EXIF comparison table.
pub fn export_image_diff_html_localized(
    result: &ImageCompareResult,
    metadata: Option<&ImageMetadataCompareResult>,
    locale: &str,
) -> String {
    let lbl = ImageReportLabels::for_locale(locale);
    let stats = &result.stats;

    let left_name = extract_filename(&result.left.path);
    let right_name = extract_filename(&result.right.path);
    let page_title = format!("{} — {} vs {}", lbl.title, left_name, right_name);

    let (status_cls, status_text) = if stats.identical {
        ("badge-ok", lbl.status_identical)
    } else {
        ("badge-diff", lbl.status_different)
    };

    let dimensions_main = if stats.same_dimensions {
        format!("{} × {}", result.left.width, result.left.height)
    } else {
        format!(
            "{} × {} vs {} × {}",
            result.left.width, result.left.height, result.right.width, result.right.height
        )
    };
    let dimensions_sub = if stats.same_dimensions {
        lbl.dim_same
    } else {
        lbl.dim_diff
    };

    let mismatch_main = format!("{:.2}%", stats.mismatch_percent);
    let mismatch_sub = format!(
        "{} / {} {}",
        format_u64_grouped(stats.mismatched_pixels),
        format_u64_grouped(stats.total_pixels),
        lbl.pixels_unit
    );

    let (ssim_main, ssim_sub) = match stats.ssim {
        Some(v) => (format!("{:.2}%", v * 100.0), format!("{v:.4}")),
        None => (lbl.na_label.to_string(), lbl.na_label.to_string()),
    };

    let (psnr_main, psnr_sub) = match stats.psnr_db {
        Some(db) => (format!("{db:.2} dB"), "RGB".to_string()),
        None if stats.ssim == Some(1.0) || stats.identical => {
            ("∞ dB".to_string(), lbl.infinite_label.to_string())
        }
        None => (lbl.na_label.to_string(), lbl.na_label.to_string()),
    };

    let max_delta_main = format!("{} / 255", stats.max_channel_delta);

    let (bbox_main, bbox_sub) = match stats.diff_bbox {
        Some(b) => (
            format!("({}, {}) · {} × {}", b.x, b.y, b.width, b.height),
            format!("{} {}", format_u64_grouped(b.pixel_count), lbl.pixels_unit),
        ),
        None => (lbl.none_label.to_string(), "—".to_string()),
    };

    let replaced_main = format!(
        "{} {}",
        format_u64_grouped(stats.ignored_replaced_pixels),
        lbl.pixels_unit
    );

    let frame_badge_html = if result.left_frame_count > 1 || result.right_frame_count > 1 {
        let total_frames = result.left_frame_count.max(result.right_frame_count);
        format!(
            "<span class=\"hdr-pill\">{}: {} / {}</span>",
            escape_html(lbl.frame_label),
            result.active_frame_index + 1,
            total_frames
        )
    } else {
        String::new()
    };

    // Build the 3 visual cards (Left, Right, Diff Overlay)
    let left_pills = build_side_pills(&result.left);
    let right_pills = build_side_pills(&result.right);
    let diff_w = result.left.width.max(result.right.width);
    let diff_h = result.left.height.max(result.right.height);
    let mut diff_pills = vec![
        format!("{diff_w} × {diff_h}"),
        format!(
            "{} {} ({:.2}%)",
            format_u64_grouped(stats.mismatched_pixels),
            escape_html(lbl.pixels_unit),
            stats.mismatch_percent
        ),
    ];
    if let Some(v) = stats.ssim {
        diff_pills.push(format!("SSIM {v:.4}"));
    }
    if let Some(db) = stats.psnr_db {
        diff_pills.push(format!("PSNR {db:.2} dB"));
    } else if stats.ssim == Some(1.0) || stats.identical {
        diff_pills.push("PSNR ∞ dB".to_string());
    }

    let mut cards_html = String::with_capacity(
        result.left.data_url.len()
            + result.right.data_url.len()
            + result.diff_data_url.len()
            + 2048,
    );
    cards_html.push_str(&render_image_card(
        "cd-zoom-left",
        lbl.card_left,
        &result.left.data_url,
        left_name,
        &result.left.path,
        &left_pills,
        &lbl,
    ));
    cards_html.push_str(&render_image_card(
        "cd-zoom-right",
        lbl.card_right,
        &result.right.data_url,
        right_name,
        &result.right.path,
        &right_pills,
        &lbl,
    ));
    cards_html.push_str(&render_image_card(
        "cd-zoom-diff",
        lbl.card_diff,
        &result.diff_data_url,
        lbl.card_diff,
        &format!("{left_name} ↔ {right_name}"),
        &diff_pills,
        &lbl,
    ));

    // Optional Metadata & EXIF comparison table
    let metadata_section_html = if let Some(meta) = metadata {
        let mut rows_html = String::with_capacity(meta.rows.len() * 180);
        for row in &meta.rows {
            let row_cls = if row.differs { "meta-diff" } else { "meta-same" };
            let (grp_cls, grp_lbl) = if row.group.eq_ignore_ascii_case("exif") {
                ("grp-exif", lbl.group_exif)
            } else {
                ("grp-basic", lbl.group_basic)
            };
            let display_label = if row.group.eq_ignore_ascii_case("basic") {
                localize_basic_field(&lbl, &row.key, &row.label)
            } else {
                row.label.as_str()
            };
            let field_key_sub = if row.group.eq_ignore_ascii_case("exif") && row.key != row.label {
                format!(
                    "<div class=\"field-key mono\">{}</div>",
                    escape_html(&row.key)
                )
            } else {
                String::new()
            };
            let left_val = match &row.left {
                Some(v) => format!("<span class=\"mono\">{}</span>", escape_html(v)),
                None => "<span class=\"missing\">—</span>".to_string(),
            };
            let right_val = match &row.right {
                Some(v) => format!("<span class=\"mono\">{}</span>", escape_html(v)),
                None => "<span class=\"missing\">—</span>".to_string(),
            };
            let (st_cls, st_text) = if row.differs {
                ("st-diff", lbl.row_diff)
            } else {
                ("st-same", lbl.row_same)
            };

            let _ = writeln!(
                rows_html,
                "<tr class=\"{row_cls}\">\
                   <td><span class=\"grp-tag {grp_cls}\">{grp_lbl}</span><span class=\"field-name\">{}</span>{field_key_sub}</td>\
                   <td class=\"val-cell\">{left_val}</td>\
                   <td class=\"val-cell\">{right_val}</td>\
                   <td class=\"st-cell\"><span class=\"st-pill {st_cls}\">{st_text}</span></td>\
                 </tr>",
                escape_html(display_label),
            );
        }

        format!(
            "<section class=\"panel\">\
               <div class=\"panel-head\">\
                 <h2>{}</h2>\
                 <span class=\"hdr-pill {}\">{} / {} {}</span>\
               </div>\
               <div class=\"table-wrap\">\
                 <table class=\"meta-table\">\
                   <thead>\
                     <tr>\
                       <th class=\"col-field\">{}</th>\
                       <th class=\"col-val\">{}</th>\
                       <th class=\"col-val\">{}</th>\
                       <th class=\"col-st\">{}</th>\
                     </tr>\
                   </thead>\
                   <tbody>\n{rows_html}</tbody>\
                 </table>\
               </div>\
             </section>",
            escape_html(lbl.section_metadata),
            if meta.differing_rows > 0 {
                "pill-warn"
            } else {
                "pill-ok"
            },
            meta.differing_rows,
            meta.rows.len(),
            escape_html(lbl.meta_diff_count),
            escape_html(lbl.col_field),
            escape_html(lbl.col_left),
            escape_html(lbl.col_right),
            escape_html(lbl.col_status),
        )
    } else {
        String::new()
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="{html_lang}" dir="{html_dir}">
<head>
<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<title>{page_title}</title>
<style>
  :root {{
    --bg: #14171d;
    --surface: #1c2029;
    --surface-2: #242936;
    --border: #313847;
    --text: #e6e9f0;
    --muted: #98a2b3;
    --accent: #38bdf8;
    --ok-bg: rgba(16, 185, 129, 0.16);
    --ok-fg: #34d399;
    --diff-bg: rgba(244, 63, 94, 0.16);
    --diff-fg: #fb7185;
    --warn-bg: rgba(245, 158, 11, 0.15);
    --warn-fg: #fbbf24;
    --checker-a: #1a1e26;
    --checker-b: #252b36;
  }}
  @media (prefers-color-scheme: light) {{
    :root {{
      --bg: #f5f7fb;
      --surface: #ffffff;
      --surface-2: #f0f3f8;
      --border: #d9e0ec;
      --text: #18202c;
      --muted: #5a6679;
      --accent: #0284c7;
      --ok-bg: rgba(16, 185, 129, 0.12);
      --ok-fg: #059669;
      --diff-bg: rgba(225, 29, 72, 0.10);
      --diff-fg: #be123c;
      --warn-bg: rgba(217, 119, 6, 0.12);
      --warn-fg: #b45309;
      --checker-a: #eef2f6;
      --checker-b: #dde4ee;
    }}
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif;
    background: var(--bg);
    color: var(--text);
    line-height: 1.5;
    -webkit-font-smoothing: antialiased;
  }}
  .wrap {{ max-width: 1440px; margin: 0 auto; padding: 20px 24px 36px; }}
  .mono {{
    font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
    direction: ltr;
    unicode-bidi: isolate;
  }}
  .report-header {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 12px;
    padding: 18px 22px;
    margin-bottom: 18px;
  }}
  .hdr-top {{
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    flex-wrap: wrap;
    margin-bottom: 10px;
  }}
  .hdr-top h1 {{ margin: 0; font-size: 19px; font-weight: 700; letter-spacing: -0.01em; }}
  .hdr-badges {{ display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }}
  .status-badge {{
    display: inline-flex;
    align-items: center;
    padding: 4px 12px;
    border-radius: 999px;
    font-size: 12.5px;
    font-weight: 700;
  }}
  .badge-ok {{ background: var(--ok-bg); color: var(--ok-fg); }}
  .badge-diff {{ background: var(--diff-bg); color: var(--diff-fg); }}
  .hdr-pill {{
    display: inline-flex;
    align-items: center;
    padding: 3px 10px;
    border-radius: 999px;
    font-size: 12px;
    font-weight: 600;
    background: var(--surface-2);
    color: var(--muted);
    border: 1px solid var(--border);
  }}
  .hdr-pill.pill-ok {{ background: var(--ok-bg); color: var(--ok-fg); border-color: transparent; }}
  .hdr-pill.pill-warn {{ background: var(--warn-bg); color: var(--warn-fg); border-color: transparent; }}
  .path-grid {{
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(280px, 1fr));
    gap: 8px 18px;
    font-size: 12.5px;
    color: var(--muted);
  }}
  .path-row {{ display: flex; gap: 8px; align-items: baseline; min-width: 0; }}
  .path-lbl {{ font-weight: 600; color: var(--text); flex-shrink: 0; }}
  .path-val {{ overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }}
  .metrics-grid {{
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(168px, 1fr));
    gap: 12px;
    margin-bottom: 18px;
  }}
  .metric-card {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 10px;
    padding: 12px 14px;
    break-inside: avoid;
  }}
  .metric-lbl {{ font-size: 11.5px; color: var(--muted); font-weight: 600; margin-bottom: 4px; }}
  .metric-val {{ font-size: 17px; font-weight: 700; font-variant-numeric: tabular-nums; word-break: break-word; }}
  .metric-val.ok {{ color: var(--ok-fg); }}
  .metric-val.diff {{ color: var(--diff-fg); }}
  .metric-sub {{ font-size: 11.5px; color: var(--muted); margin-top: 2px; font-variant-numeric: tabular-nums; }}
  .panel {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 12px;
    padding: 16px 18px;
    margin-bottom: 18px;
  }}
  .panel-head {{
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    flex-wrap: wrap;
    margin-bottom: 14px;
  }}
  .panel-head h2 {{ margin: 0; font-size: 15.5px; font-weight: 700; }}
  .visual-grid {{
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
    gap: 14px;
  }}
  .img-card {{
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: 10px;
    overflow: hidden;
    display: flex;
    flex-direction: column;
    break-inside: avoid;
  }}
  .img-card-head {{
    padding: 10px 12px;
    border-bottom: 1px solid var(--border);
  }}
  .img-card-title {{ font-size: 13px; font-weight: 700; }}
  .img-card-path {{
    font-size: 11.5px;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }}
  .zoom-toggle {{ position: absolute; opacity: 0; pointer-events: none; }}
  .img-stage {{
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    min-height: 220px;
    max-height: 400px;
    padding: 12px;
    cursor: zoom-in;
    background-image:
      linear-gradient(45deg, var(--checker-b) 25%, transparent 25%),
      linear-gradient(-45deg, var(--checker-b) 25%, transparent 25%),
      linear-gradient(45deg, transparent 75%, var(--checker-b) 75%),
      linear-gradient(-45deg, transparent 75%, var(--checker-b) 75%);
    background-size: 16px 16px;
    background-position: 0 0, 0 8px, 8px -8px, -8px 0;
    background-color: var(--checker-a);
  }}
  .img-stage img {{
    max-width: 100%;
    max-height: 376px;
    object-fit: contain;
    image-rendering: auto;
    border-radius: 4px;
    box-shadow: 0 2px 10px rgba(0, 0, 0, 0.25);
  }}
  .img-empty {{ cursor: default; color: var(--muted); font-size: 12.5px; }}
  .zoom-tip {{
    position: absolute;
    inset-block-end: 8px;
    inset-inline-end: 8px;
    font-size: 11px;
    padding: 2px 8px;
    border-radius: 999px;
    background: rgba(15, 23, 42, 0.72);
    color: #e2e8f0;
    opacity: 0;
    transition: opacity 0.15s ease;
    pointer-events: none;
  }}
  .img-stage:hover .zoom-tip {{ opacity: 1; }}
  .zoom-toggle:checked + .img-stage {{
    position: fixed;
    inset: 0;
    z-index: 9999;
    max-height: none;
    min-height: 100vh;
    padding: 28px;
    background: rgba(10, 12, 18, 0.92);
    cursor: zoom-out;
  }}
  .zoom-toggle:checked + .img-stage img {{
    max-width: 95vw;
    max-height: 92vh;
    box-shadow: 0 12px 48px rgba(0, 0, 0, 0.6);
  }}
  .zoom-toggle:checked + .img-stage .zoom-tip {{ display: none; }}
  .img-card-meta {{
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    padding: 9px 12px;
    border-top: 1px solid var(--border);
    background: var(--surface);
  }}
  .pill {{
    font-size: 11px;
    color: var(--muted);
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 2px 7px;
  }}
  .table-wrap {{ overflow-x: auto; }}
  .meta-table {{
    width: 100%;
    border-collapse: collapse;
    font-size: 12.5px;
  }}
  .meta-table th {{
    text-align: start;
    padding: 8px 10px;
    background: var(--surface-2);
    color: var(--muted);
    font-weight: 600;
    border-bottom: 1px solid var(--border);
    white-space: nowrap;
  }}
  .meta-table td {{
    padding: 7px 10px;
    border-bottom: 1px solid var(--border);
    vertical-align: top;
    word-break: break-word;
  }}
  .meta-table tr.meta-diff {{ background: var(--diff-bg); }}
  .col-field {{ width: 24%; }}
  .col-val {{ width: 33%; }}
  .col-st {{ width: 10%; }}
  .grp-tag {{
    display: inline-block;
    font-size: 10px;
    font-weight: 700;
    padding: 1px 6px;
    border-radius: 4px;
    margin-inline-end: 6px;
    vertical-align: middle;
  }}
  .grp-basic {{ background: var(--surface-2); color: var(--muted); border: 1px solid var(--border); }}
  .grp-exif {{ background: rgba(56, 189, 248, 0.16); color: var(--accent); }}
  .field-name {{ font-weight: 600; }}
  .field-key {{ font-size: 11px; color: var(--muted); margin-top: 2px; }}
  .missing {{ color: var(--muted); opacity: 0.6; }}
  .st-cell {{ white-space: nowrap; }}
  .st-pill {{
    display: inline-block;
    font-size: 11px;
    font-weight: 700;
    padding: 2px 8px;
    border-radius: 999px;
  }}
  .st-same {{ background: var(--ok-bg); color: var(--ok-fg); }}
  .st-diff {{ background: var(--diff-bg); color: var(--diff-fg); }}
  footer {{
    text-align: center;
    font-size: 11.5px;
    color: var(--muted);
    margin-top: 10px;
  }}
  @media print {{
    :root {{
      --bg: #ffffff;
      --surface: #ffffff;
      --surface-2: #f6f8fa;
      --border: #d0d7de;
      --text: #111827;
      --muted: #4b5563;
      --checker-a: #f3f4f6;
      --checker-b: #e5e7eb;
    }}
    body {{ background: #ffffff; color: #111827; }}
    .wrap {{ padding: 0; max-width: none; }}
    .zoom-tip {{ display: none !important; }}
    .zoom-toggle:checked + .img-stage {{
      position: relative;
      inset: auto;
      min-height: 180px;
      max-height: 320px;
      padding: 8px;
      background: var(--checker-a);
    }}
    .img-stage {{ max-height: 280px; min-height: 140px; }}
    .img-stage img {{ max-height: 260px; box-shadow: none; }}
    .panel, .report-header {{ box-shadow: none; }}
    .meta-table tr {{ break-inside: avoid; }}
  }}
</style>
</head>
<body>
<div class="wrap">
  <header class="report-header">
    <div class="hdr-top">
      <h1>{heading}</h1>
      <div class="hdr-badges">
        <span class="status-badge {status_cls}">{status_text}</span>
        {frame_badge_html}
      </div>
    </div>
    <div class="path-grid">
      <div class="path-row"><span class="path-lbl">{subtitle_left}:</span><span class="path-val mono" title="{left_path}">{left_path}</span></div>
      <div class="path-row"><span class="path-lbl">{subtitle_right}:</span><span class="path-val mono" title="{right_path}">{right_path}</span></div>
    </div>
  </header>

  <section class="metrics-grid">
    <div class="metric-card">
      <div class="metric-lbl">{metric_status}</div>
      <div class="metric-val {metric_status_cls}">{status_text}</div>
      <div class="metric-sub">{dimensions_sub}</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_dimensions}</div>
      <div class="metric-val mono">{dimensions_main}</div>
      <div class="metric-sub">{dimensions_sub}</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_mismatched}</div>
      <div class="metric-val">{mismatch_main}</div>
      <div class="metric-sub">{mismatch_sub}</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_ssim}</div>
      <div class="metric-val">{ssim_main}</div>
      <div class="metric-sub">{ssim_sub}</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_psnr}</div>
      <div class="metric-val">{psnr_main}</div>
      <div class="metric-sub">{psnr_sub}</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_max_delta}</div>
      <div class="metric-val">{max_delta_main}</div>
      <div class="metric-sub">0..255</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_diff_bbox}</div>
      <div class="metric-val mono">{bbox_main}</div>
      <div class="metric-sub">{bbox_sub}</div>
    </div>
    <div class="metric-card">
      <div class="metric-lbl">{metric_replaced_colors}</div>
      <div class="metric-val">{replaced_main}</div>
      <div class="metric-sub">{none_or_ignored_sub}</div>
    </div>
  </section>

  <section class="panel">
    <div class="panel-head">
      <h2>{section_visual}</h2>
    </div>
    <div class="visual-grid">
{cards_html}    </div>
  </section>

  {metadata_section_html}

  <footer>{footer_note}</footer>
</div>
</body>
</html>"#,
        html_lang = lbl.html_lang,
        html_dir = lbl.html_dir,
        page_title = escape_html(&page_title),
        heading = escape_html(lbl.title),
        status_cls = status_cls,
        status_text = escape_html(status_text),
        frame_badge_html = frame_badge_html,
        subtitle_left = escape_html(lbl.subtitle_left),
        subtitle_right = escape_html(lbl.subtitle_right),
        left_path = escape_html(&result.left.path),
        right_path = escape_html(&result.right.path),
        metric_status = escape_html(lbl.metric_status),
        metric_status_cls = if stats.identical { "ok" } else { "diff" },
        metric_dimensions = escape_html(lbl.metric_dimensions),
        dimensions_main = escape_html(&dimensions_main),
        dimensions_sub = escape_html(dimensions_sub),
        metric_mismatched = escape_html(lbl.metric_mismatched),
        mismatch_main = escape_html(&mismatch_main),
        mismatch_sub = escape_html(&mismatch_sub),
        metric_ssim = escape_html(lbl.metric_ssim),
        ssim_main = escape_html(&ssim_main),
        ssim_sub = escape_html(&ssim_sub),
        metric_psnr = escape_html(lbl.metric_psnr),
        psnr_main = escape_html(&psnr_main),
        psnr_sub = escape_html(&psnr_sub),
        metric_max_delta = escape_html(lbl.metric_max_delta),
        max_delta_main = escape_html(&max_delta_main),
        metric_diff_bbox = escape_html(lbl.metric_diff_bbox),
        bbox_main = escape_html(&bbox_main),
        bbox_sub = escape_html(&bbox_sub),
        metric_replaced_colors = escape_html(lbl.metric_replaced_colors),
        replaced_main = escape_html(&replaced_main),
        none_or_ignored_sub = if stats.ignored_replaced_pixels == 0 {
            escape_html(lbl.none_label)
        } else {
            format!(
                "{:.2}%",
                if stats.total_pixels == 0 {
                    0.0
                } else {
                    (stats.ignored_replaced_pixels as f64 / stats.total_pixels as f64) * 100.0
                }
            )
        },
        section_visual = escape_html(lbl.section_visual),
        cards_html = cards_html,
        metadata_section_html = metadata_section_html,
        footer_note = escape_html(lbl.footer_note),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        build_metadata_rows, compare_image_metadata, compare_images, DiffBoundingBox, ExifTagDto,
        ImageCompareResult, ImageDiffStats, ImageMetaDto, ImageMetadataCompare, ImageMetadataDto,
    };
    use image::{Rgba, RgbaImage};

    fn sample_compare_result(identical: bool) -> ImageCompareResult {
        ImageCompareResult {
            left: ImageMetaDto {
                path: r"C:\assets\left_hero.png".into(),
                width: 640,
                height: 480,
                format: "PNG".into(),
                color_type: "Rgba8".into(),
                file_size: 24_576,
                sha256: "abcdef0123456789abcdef0123456789".into(),
                data_url: "data:image/png;base64,iVBORw0KGgo=".into(),
                exif_orientation: None,
                icc_profile: None,
                bit_depth: Some(8),
            },
            right: ImageMetaDto {
                path: r"C:\assets\right_hero.png".into(),
                width: 640,
                height: 480,
                format: "PNG".into(),
                color_type: "Rgba8".into(),
                file_size: 25_088,
                sha256: "0123456789abcdef0123456789abcdef".into(),
                data_url: "data:image/png;base64,AAAA////AA==".into(),
                exif_orientation: None,
                icc_profile: None,
                bit_depth: Some(8),
            },
            diff_data_url: "data:image/png;base64,R0lGODlhAQABAIAA".into(),
            stats: ImageDiffStats {
                total_pixels: 307_200,
                mismatched_pixels: if identical { 0 } else { 1_250 },
                mismatch_percent: if identical { 0.0 } else { 0.4069 },
                max_channel_delta: if identical { 0 } else { 184 },
                identical,
                same_dimensions: true,
                diff_bbox: if identical {
                    None
                } else {
                    Some(DiffBoundingBox {
                        x: 12,
                        y: 34,
                        width: 120,
                        height: 80,
                        pixel_count: 1_250,
                    })
                },
                svg_diff_stats: None,
                ignored_replaced_pixels: if identical { 0 } else { 42 },
                ssim: Some(if identical { 1.0 } else { 0.9876 }),
                psnr_db: if identical { None } else { Some(36.42) },
            },
            left_frame_count: 1,
            right_frame_count: 1,
            active_frame_index: 0,
        }
    }

    #[test]
    fn html_report_embeds_real_data_urls_metrics_and_metadata_table() {
        let tmp = std::env::temp_dir().join(format!(
            "cleardiff_media_html_report_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let p_left = tmp.join("before.png");
        let p_right = tmp.join("after.png");

        let img_a = RgbaImage::from_pixel(16, 16, Rgba([60, 120, 180, 255]));
        let mut img_b = img_a.clone();
        img_b.put_pixel(5, 6, Rgba([250, 20, 10, 255]));
        img_a.save(&p_left).unwrap();
        img_b.save(&p_right).unwrap();

        let cmp = compare_images(&p_left, &p_right, 0, false).unwrap();
        let meta = compare_image_metadata(&p_left, &p_right).unwrap();

        let html = export_image_diff_html_localized(&cmp, Some(&meta), "en");
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("<html lang=\"en\" dir=\"ltr\">"));
        assert!(html.contains(&cmp.left.data_url));
        assert!(html.contains(&cmp.right.data_url));
        assert!(html.contains(&cmp.diff_data_url));
        assert!(html.contains("16 × 16"));
        assert!(html.contains("Perceptual SSIM"));
        assert!(html.contains("PSNR"));
        assert!(html.contains("dB"));
        assert!(html.contains("Metadata &amp; EXIF Comparison"));
        assert!(html.contains("meta-diff"));
        // Each embedded PNG data URL appears exactly once (CSS checkbox zoom avoids duplication)
        assert_eq!(html.matches(&cmp.diff_data_url).count(), 1);

        // Identical images render ∞ dB and 100.00% SSIM
        let same_cmp = compare_images(&p_left, &p_left, 0, false).unwrap();
        let same_html = export_image_diff_html(&same_cmp, None);
        assert!(same_html.contains("100.00%"));
        assert!(same_html.contains("1.0000"));
        assert!(same_html.contains("∞ dB"));
        assert!(!same_html.contains("<table class=\"meta-table\">"));

        // Verify ImageMetadataCompareResult type alias works directly
        let meta_alias: &ImageMetadataCompareResult = &meta;
        let zh_html = export_image_diff_html_localized(&cmp, Some(meta_alias), "zh-CN");
        assert!(zh_html.contains("<table class=\"meta-table\">"));
        assert!(zh_html.contains("元数据与 EXIF 对比"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn html_report_escapes_all_xss_vectors_and_rejects_unsafe_data_urls() {
        let mut res = sample_compare_result(false);
        res.left.path = r#"C:\tmp\<script>alert("L")</script>&'test'.png"#.into();
        res.right.path = r#"C:\tmp\"><img src=x onerror=alert(1)>.png"#.into();
        res.left.format = "PNG<b>".into();
        res.right.color_type = "Rgba8\"onclick=\"evil()".into();
        res.left.data_url = "javascript:alert(1)".into();
        res.right.data_url = "data:image/png;base64,\" onerror=\"alert(2)".into();

        let left_meta = ImageMetadataDto {
            path: res.left.path.clone(),
            format: res.left.format.clone(),
            width: 640,
            height: 480,
            color_type: res.left.color_type.clone(),
            bits_per_pixel: 32,
            has_alpha: true,
            file_size: 24_576,
            sha256: "<svg onload=alert(3)>".into(),
            exif: vec![ExifTagDto {
                key: "Exif.<BadKey>".into(),
                name: "<BadName>".into(),
                group: "Exif".into(),
                value: "<script>steal()</script> & \"quotes\"".into(),
            }],
            exif_orientation: None,
        };
        let mut right_meta = left_meta.clone();
        right_meta.exif = vec![ExifTagDto {
            key: "Exif.<BadKey>".into(),
            name: "<BadName>".into(),
            group: "Exif".into(),
            value: "SafeValue".into(),
        }];
        let rows = build_metadata_rows(&left_meta, &right_meta);
        let differing_rows = rows.iter().filter(|r| r.differs).count() as u32;
        let meta_cmp = ImageMetadataCompare {
            left: left_meta,
            right: right_meta,
            rows,
            differing_rows,
        };

        let html = export_image_diff_html_localized(&res, Some(&meta_cmp), "en");
        assert!(!html.contains("<script>"));
        assert!(!html.contains("<img src=x"));
        assert!(!html.contains("javascript:alert"));
        assert!(!html.contains("onerror=\"alert"));
        assert!(!html.contains("onclick=\"evil()"));
        assert!(!html.contains("<svg onload"));
        assert!(html.contains("&lt;script&gt;alert(&quot;L&quot;)&lt;/script&gt;"));
        assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
        assert!(html.contains("Rgba8&quot;onclick=&quot;evil()"));
        assert!(html.contains("&lt;svg onload=alert(3)&gt;"));
        assert!(html.contains("&lt;script&gt;steal()&lt;/script&gt;"));
        // Unsafe left & right data_urls fall back to safe placeholder, valid diff_data_url stays embedded
        assert_eq!(html.matches("Preview not embedded").count(), 2);
        assert!(html.contains(&res.diff_data_url));
    }

    #[test]
    fn html_report_localizes_all_17_locales_with_rtl_arabic_and_english_fallback() {
        let res = sample_compare_result(false);
        let en_html = export_image_diff_html_localized(&res, None, "en");
        assert!(en_html.contains("ClearDiff Image Compare Report"));
        assert!(en_html.contains("98.76%"));
        assert!(en_html.contains("0.9876"));
        assert!(en_html.contains("36.42 dB"));
        assert!(en_html.contains("(12, 34) · 120 × 80"));
        assert!(en_html.contains("42 px"));

        let cases: [(&str, &str, &str, &str); 17] = [
            ("zh-CN", "zh-CN", "ltr", "ClearDiff 图片对比报告"),
            ("zh-TW", "zh-Hant", "ltr", "ClearDiff 圖片比對報告"),
            ("en", "en", "ltr", "ClearDiff Image Compare Report"),
            ("ja", "ja", "ltr", "ClearDiff 画像比較レポート"),
            ("ko", "ko", "ltr", "ClearDiff 이미지 비교 보고서"),
            ("de", "de", "ltr", "ClearDiff Bildvergleichsbericht"),
            ("fr", "fr", "ltr", "Rapport de comparaison d’images — ClearDiff"),
            ("es", "es", "ltr", "Informe de comparación de imágenes — ClearDiff"),
            ("pt", "pt-BR", "ltr", "Relatório de comparação de imagens — ClearDiff"),
            ("ru", "ru", "ltr", "Отчёт сравнения изображений — ClearDiff"),
            ("ar", "ar", "rtl", "تقرير مقارنة الصور — ClearDiff"),
            ("hi", "hi", "ltr", "ClearDiff छवि तुलना रिपोर्ट"),
            ("bn", "bn", "ltr", "ClearDiff ছবির তুলনা প্রতিবেদন"),
            ("id", "id", "ltr", "Laporan Perbandingan Gambar — ClearDiff"),
            ("it", "it", "ltr", "Rapporto di confronto immagini — ClearDiff"),
            ("tr", "tr", "ltr", "ClearDiff Görsel Karşılaştırma Raporu"),
            ("vi", "vi", "ltr", "Báo cáo so sánh hình ảnh — ClearDiff"),
        ];

        for (locale, expected_lang, expected_dir, expected_title) in cases {
            let html = export_image_diff_html_localized(&res, None, locale);
            let expected_root = format!("<html lang=\"{expected_lang}\" dir=\"{expected_dir}\">");
            assert!(
                html.contains(&expected_root),
                "missing {expected_root} for locale {locale}"
            );
            assert!(
                html.contains(expected_title),
                "missing localized title '{expected_title}' for locale {locale}"
            );
            // Enforce clean report footer with zero external repository links
            assert!(!html.to_ascii_lowercase().contains("https://"));
        }

        // Unknown locale cleanly falls back to English
        let fallback = export_image_diff_html_localized(&res, None, "xx-ZZ");
        assert!(fallback.contains("<html lang=\"en\" dir=\"ltr\">"));
        assert!(fallback.contains("ClearDiff Image Compare Report"));
    }
}
