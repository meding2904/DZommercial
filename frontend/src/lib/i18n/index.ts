import { locale } from './locale.svelte';

export type Locale = 'en' | 'fr' | 'ar';

export const LOCALES = ['en', 'fr', 'ar'] as const;

/** Each language names itself, so a reader can find their own without knowing the others. */
export const localeNames: Record<Locale, string> = {
	en: 'English',
	fr: 'Français',
	ar: 'العربية'
};

const en = {
	'lang.label': 'Language',

	'nav.main': 'Main',
	'nav.mobile': 'Mobile',
	'nav.shop': 'Shop',
	'nav.build': 'Build your PC',
	'nav.about': 'About',
	'nav.contact': 'Contact',

	'header.menu': 'Menu',
	'header.close': 'Close',
	'header.home': '{brand}, home',
	'header.skip': 'Skip to content',
	'header.themeToLight': 'Switch to light mode',
	'header.themeToDark': 'Switch to dark mode',

	'cart.bag': 'Bag',
	'cart.bagOne': 'Bag, {count} item',
	'cart.bagOther': 'Bag, {count} items',
	'cart.title': 'Your bag',
	'cart.lead': 'The formulas you have chosen, before they go to the courier.',
	'cart.loading': 'Loading your bag…',
	'cart.emptyKicker': 'Empty bag',
	'cart.emptyTitle': 'Your bag is empty.',
	'cart.emptyBody': 'The shelf is one page over.',
	'cart.emptyCta': 'Shop the shelf',
	'cart.inBag': 'In your bag',
	'cart.remove': 'Remove',
	'cart.removeAria': 'Remove {name} from the bag',
	'cart.quantityAria': 'Quantity for {name}',
	'cart.soldOut': 'Sold out',
	'cart.lineTotal': 'Line total',
	'cart.summary': 'Order summary',
	'cart.continue': 'Continue to checkout',
	'cart.addAnother': 'Add another formula',
	'cart.soldOutWarning': 'Remove the sold-out formula before you continue.',
	'cart.cashNote': 'Cash on delivery. Pay the courier when the order arrives.',
	'cart.removed': 'Product removed from the bag.',
	'cart.removedAnnounce': '{name} removed from the bag. Bag subtotal {subtotal}.',
	'cart.qtyAnnounce': '{name}, quantity {quantity}. Bag subtotal {subtotal}.',
	'cart.limitNotice': 'Only {limit} can go in one bag. The quantity changed from {requested} to {limit}.',
	'cart.outOfStockNotice': 'This product is sold out. Remove it to place the order.',

	'summary.subtotal': 'Subtotal',
	'summary.shipping': 'Shipping',
	'summary.free': 'Free',
	'summary.freeOnOrder': 'Shipping is free on this order.',
	'summary.shippingNote': 'Shipping is {price}. Free over {threshold}.',
	'summary.total': 'Total',

	'account.account': 'Account',
	'account.signIn': 'Sign in',
	'account.yourAccount': 'Your account',

	'checkout.title': 'Checkout',
	'checkout.lead': 'Cash on delivery across Algeria. We call before the order leaves the house.',
	'checkout.deliveryDetails': 'Delivery details',
	'checkout.name': 'Full name',
	'checkout.email': 'Email',
	'checkout.phone': 'Phone',
	'checkout.phoneHint': 'Algerian mobile, for example 0550 12 34 56.',
	'checkout.wilaya': 'Wilaya',
	'checkout.commune': 'Commune',
	'checkout.communeLocked': 'The stop desk sets the commune.',
	'checkout.delivery': 'Delivery',
	'checkout.home': 'Home delivery',
	'checkout.homeHint': 'To your door.',
	'checkout.stopDesk': 'Stop desk',
	'checkout.stopDeskHint': 'Collect from a courier desk.',
	'checkout.address': 'Address',
	'checkout.addressHint': 'Street, building, floor.',
	'checkout.notes': 'Notes',
	'checkout.notesHint': 'Optional. Gate codes, floor, a time that suits you.',
	'checkout.payment': 'Payment',
	'checkout.cash': 'Cash on delivery',
	'checkout.cashNote': 'The courier collects the total in cash. No card is charged here.',
	'checkout.terms': 'I accept the terms of service.',
	'checkout.placeOrder': 'Place the order',
	'checkout.placing': 'Placing the order…',
	'checkout.summary': 'Your order',
	'checkout.editBag': 'Edit bag',
	'checkout.payCourier': 'Pay the courier when the order arrives.',
	'checkout.totalCod': 'Total, cash on delivery',
	'checkout.noCard': 'No card is taken on this site.',
	'checkout.coupon': 'Coupon code',
	'checkout.couponPlaceholder': 'Enter a code',
	'checkout.applyCoupon': 'Apply',
	'checkout.couponApplied': 'Coupon applied.',
	'summary.discount': 'Discount',

	'footer.shop': 'Shop',
	'footer.practical': 'Practical',
	'footer.shipping': 'Shipping',
	'footer.returns': 'Returns',
	'footer.privacy': 'Privacy',
	'footer.terms': 'Terms of service',
	'footer.credits': 'Photography credits',
	'footer.contact': 'Contact'
} as const;

export type TranslationKey = keyof typeof en;

const fr: Record<TranslationKey, string> = {
	'lang.label': 'Langue',

	'nav.main': 'Navigation principale',
	'nav.mobile': 'Navigation mobile',
	'nav.shop': 'Boutique',
	'nav.build': 'Composez votre PC',
	'nav.about': 'La maison',
	'nav.contact': 'Contact',

	'header.menu': 'Menu',
	'header.close': 'Fermer',
	'header.home': '{brand}, accueil',
	'header.skip': 'Aller au contenu',
	'header.themeToLight': 'Passer en mode clair',
	'header.themeToDark': 'Passer en mode sombre',

	'cart.bag': 'Sac',
	'cart.bagOne': 'Sac, {count} article',
	'cart.bagOther': 'Sac, {count} articles',
	'cart.title': 'Votre sac',
	'cart.lead': 'Les formules que vous avez choisies, avant leur départ chez le transporteur.',
	'cart.loading': 'Chargement de votre sac…',
	'cart.emptyKicker': 'Sac vide',
	'cart.emptyTitle': 'Votre sac est vide.',
	'cart.emptyBody': 'L\'étagère est à une page d\'ici.',
	'cart.emptyCta': 'Parcourir l\'étagère',
	'cart.inBag': 'Dans votre sac',
	'cart.remove': 'Retirer',
	'cart.removeAria': 'Retirer {name} du sac',
	'cart.quantityAria': 'Quantité pour {name}',
	'cart.soldOut': 'Épuisé',
	'cart.lineTotal': 'Total de la ligne',
	'cart.summary': 'Récapitulatif',
	'cart.continue': 'Passer à la commande',
	'cart.addAnother': 'Ajouter une autre formule',
	'cart.soldOutWarning': 'Retirez la formule épuisée avant de continuer.',
	'cart.cashNote': 'Paiement à la livraison. Réglez le transporteur à la réception.',
	'cart.removed': 'Produit retiré du sac.',
	'cart.removedAnnounce': '{name} retiré du sac. Sous-total du sac {subtotal}.',
	'cart.qtyAnnounce': '{name}, quantité {quantity}. Sous-total du sac {subtotal}.',
	'cart.limitNotice':
		'Seulement {limit} par sac. La quantité est passée de {requested} à {limit}.',
	'cart.outOfStockNotice': 'Ce produit est épuisé. Retirez-le pour passer la commande.',

	'summary.subtotal': 'Sous-total',
	'summary.shipping': 'Livraison',
	'summary.free': 'Offerte',
	'summary.freeOnOrder': 'La livraison est offerte pour cette commande.',
	'summary.shippingNote': 'Livraison {price}. Offerte dès {threshold}.',
	'summary.total': 'Total',

	'account.account': 'Compte',
	'account.signIn': 'Se connecter',
	'account.yourAccount': 'Votre compte',

	'checkout.title': 'Commande',
	'checkout.lead':
		'Paiement à la livraison partout en Algérie. Nous appelons avant le départ de la commande.',
	'checkout.deliveryDetails': 'Détails de livraison',
	'checkout.name': 'Nom complet',
	'checkout.email': 'E-mail',
	'checkout.phone': 'Téléphone',
	'checkout.phoneHint': 'Mobile algérien, par exemple 0550 12 34 56.',
	'checkout.wilaya': 'Wilaya',
	'checkout.commune': 'Commune',
	'checkout.communeLocked': 'Le bureau relais fixe la commune.',
	'checkout.delivery': 'Livraison',
	'checkout.home': 'Livraison à domicile',
	'checkout.homeHint': 'Jusqu\'à votre porte.',
	'checkout.stopDesk': 'Bureau relais',
	'checkout.stopDeskHint': 'À retirer au bureau du transporteur.',
	'checkout.address': 'Adresse',
	'checkout.addressHint': 'Rue, immeuble, étage.',
	'checkout.notes': 'Remarques',
	'checkout.notesHint': 'Facultatif. Code d\'entrée, étage, un horaire qui vous convient.',
	'checkout.payment': 'Paiement',
	'checkout.cash': 'Paiement à la livraison',
	'checkout.cashNote':
		'Le transporteur encaisse le total en espèces. Aucune carte n\'est débitée ici.',
	'checkout.terms': 'J\'accepte les conditions générales.',
	'checkout.placeOrder': 'Valider la commande',
	'checkout.placing': 'Envoi de la commande…',
	'checkout.summary': 'Votre commande',
	'checkout.editBag': 'Modifier le sac',
	'checkout.payCourier': 'Réglez le transporteur à la réception.',
	'checkout.totalCod': 'Total, paiement à la livraison',
	'checkout.noCard': 'Aucune carte n\'est demandée sur ce site.',
	'checkout.coupon': 'Code promo',
	'checkout.couponPlaceholder': 'Saisir un code',
	'checkout.applyCoupon': 'Appliquer',
	'checkout.couponApplied': 'Code promo appliqué.',
	'summary.discount': 'Remise',

	'footer.shop': 'Boutique',
	'footer.practical': 'Pratique',
	'footer.shipping': 'Livraison',
	'footer.returns': 'Retours',
	'footer.privacy': 'Confidentialité',
	'footer.terms': 'Conditions générales',
	'footer.credits': 'Crédits photo',
	'footer.contact': 'Contact'
};

const ar: Record<TranslationKey, string> = {
	'lang.label': 'اللغة',

	'nav.main': 'التنقل الرئيسي',
	'nav.mobile': 'التنقل على الهاتف',
	'nav.shop': 'المتجر',
	'nav.build': 'جهّز حاسوبك',
	'nav.about': 'عن الدار',
	'nav.contact': 'اتصل بنا',

	'header.menu': 'القائمة',
	'header.close': 'إغلاق',
	'header.home': '{brand}، الصفحة الرئيسية',
	'header.skip': 'انتقل إلى المحتوى',
	'header.themeToLight': 'التبديل إلى الوضع الفاتح',
	'header.themeToDark': 'التبديل إلى الوضع الداكن',

	'cart.bag': 'الحقيبة',
	'cart.bagOne': 'الحقيبة، {count} منتج',
	'cart.bagOther': 'الحقيبة، {count} منتجات',
	'cart.title': 'حقيبتك',
	'cart.lead': 'الصيغ التي اخترتها، قبل أن تذهب إلى شركة التوصيل.',
	'cart.loading': 'جارٍ تحميل حقيبتك…',
	'cart.emptyKicker': 'حقيبة فارغة',
	'cart.emptyTitle': 'حقيبتك فارغة.',
	'cart.emptyBody': 'الرف على بعد صفحة واحدة.',
	'cart.emptyCta': 'تسوّق من الرف',
	'cart.inBag': 'في حقيبتك',
	'cart.remove': 'إزالة',
	'cart.removeAria': 'إزالة {name} من الحقيبة',
	'cart.quantityAria': 'الكمية لـ {name}',
	'cart.soldOut': 'نفد المخزون',
	'cart.lineTotal': 'إجمالي السطر',
	'cart.summary': 'ملخص الطلب',
	'cart.continue': 'المتابعة إلى الدفع',
	'cart.addAnother': 'أضف صيغة أخرى',
	'cart.soldOutWarning': 'أزل الصيغة النافدة قبل المتابعة.',
	'cart.cashNote': 'الدفع عند الاستلام. ادفع لشركة التوصيل عند وصول الطلب.',
	'cart.removed': 'أُزيل المنتج من الحقيبة.',
	'cart.removedAnnounce': 'أُزيل {name} من الحقيبة. المجموع الفرعي للحقيبة {subtotal}.',
	'cart.qtyAnnounce': '{name}، الكمية {quantity}. المجموع الفرعي للحقيبة {subtotal}.',
	'cart.limitNotice': 'يمكن وضع {limit} فقط في الحقيبة. تغيّرت الكمية من {requested} إلى {limit}.',
	'cart.outOfStockNotice': 'نفد مخزون هذا المنتج. أزله لتتمكن من إتمام الطلب.',

	'summary.subtotal': 'المجموع الفرعي',
	'summary.shipping': 'التوصيل',
	'summary.free': 'مجاني',
	'summary.freeOnOrder': 'التوصيل مجاني لهذا الطلب.',
	'summary.shippingNote': 'التوصيل {price}. مجاني فوق {threshold}.',
	'summary.total': 'المجموع',

	'account.account': 'الحساب',
	'account.signIn': 'تسجيل الدخول',
	'account.yourAccount': 'حسابك',

	'checkout.title': 'الدفع',
	'checkout.lead': 'الدفع عند الاستلام في كل الجزائر. نتصل بك قبل خروج الطلب من الدار.',
	'checkout.deliveryDetails': 'بيانات التوصيل',
	'checkout.name': 'الاسم الكامل',
	'checkout.email': 'البريد الإلكتروني',
	'checkout.phone': 'الهاتف',
	'checkout.phoneHint': 'رقم جزائري، مثال 0550 12 34 56.',
	'checkout.wilaya': 'الولاية',
	'checkout.commune': 'البلدية',
	'checkout.communeLocked': 'مكتب التوصيل يحدد البلدية.',
	'checkout.delivery': 'التوصيل',
	'checkout.home': 'توصيل إلى المنزل',
	'checkout.homeHint': 'إلى بابك.',
	'checkout.stopDesk': 'مكتب التوصيل',
	'checkout.stopDeskHint': 'استلام من مكتب شركة التوصيل.',
	'checkout.address': 'العنوان',
	'checkout.addressHint': 'الشارع، المبنى، الطابق.',
	'checkout.notes': 'ملاحظات',
	'checkout.notesHint': 'اختياري. رمز البوابة، الطابق، وقت يناسبك.',
	'checkout.payment': 'الدفع',
	'checkout.cash': 'الدفع عند الاستلام',
	'checkout.cashNote': 'تحصّل شركة التوصيل المبلغ نقداً. لا يُخصم أي مبلغ من بطاقة هنا.',
	'checkout.terms': 'أوافق على شروط الخدمة.',
	'checkout.placeOrder': 'تأكيد الطلب',
	'checkout.placing': 'جارٍ إرسال الطلب…',
	'checkout.summary': 'طلبك',
	'checkout.editBag': 'تعديل الحقيبة',
	'checkout.payCourier': 'ادفع لشركة التوصيل عند وصول الطلب.',
	'checkout.totalCod': 'المجموع، الدفع عند الاستلام',
	'checkout.noCard': 'لا تُطلب أي بطاقة على هذا الموقع.',
	'checkout.coupon': 'رمز الخصم',
	'checkout.couponPlaceholder': 'أدخل الرمز',
	'checkout.applyCoupon': 'تطبيق',
	'checkout.couponApplied': 'تم تطبيق رمز الخصم.',
	'summary.discount': 'الخصم',

	'footer.shop': 'المتجر',
	'footer.practical': 'معلومات عملية',
	'footer.shipping': 'التوصيل',
	'footer.returns': 'الإرجاع',
	'footer.privacy': 'الخصوصية',
	'footer.terms': 'شروط الخدمة',
	'footer.credits': 'حقوق الصور',
	'footer.contact': 'اتصل بنا'
};

export const dictionaries: Record<Locale, Record<TranslationKey, string>> = { en, fr, ar };

export function translate(
	locale: Locale,
	key: TranslationKey,
	params?: Record<string, string | number>
): string {
	const template = dictionaries[locale][key] ?? en[key];
	if (!params) return template;

	return template.replace(/\{(\w+)\}/g, (placeholder, name: string) =>
		name in params ? String(params[name]) : placeholder
	);
}

/** Reads the active locale, so a call inside a template updates when the language changes. */
export function t(key: TranslationKey, params?: Record<string, string | number>): string {
	return translate(locale.current, key, params);
}

export { LOCALE_STORAGE_KEY, direction, isLocale, locale } from './locale.svelte';
