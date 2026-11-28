(function () {
	try {
		var path = window.location.pathname;
		// The admin is English only; the storefront language must not flip it.
		if (path === '/admin' || path.indexOf('/admin/') === 0) return;

		var saved = localStorage.getItem('azahar_locale');
		var locale = saved === 'fr' || saved === 'ar' ? saved : 'en';
		document.documentElement.lang = locale;
		document.documentElement.dir = locale === 'ar' ? 'rtl' : 'ltr';
	} catch (error) {
		// The document keeps the English defaults written in app.html.
	}
})();
