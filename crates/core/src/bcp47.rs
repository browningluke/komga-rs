//! Ports `BCP47TagValidator.kt`, which relies on ICU's `ULocale`.
use icu_locale::Locale;

/// ISO 639 codes replaced by ICU, as `from:to`.
const REPLACED: &str = "aar:aa abk:ab afr:af aka:ak amh:am ara:ar arg:an asm:as ava:av ave:ae aym:ay aze:az bak:ba \
bam:bm bel:be ben:bn bis:bi bod:bo bos:bs bre:br bul:bg cat:ca ces:cs cha:ch che:ce chu:cu chv:cv cor:kw cos:co \
cre:cr cym:cy dan:da deu:de div:dv dzo:dz ell:el eng:en epo:eo est:et eus:eu ewe:ee fao:fo fas:fa fij:fj fin:fi \
fra:fr fry:fy ful:ff gla:gd gle:ga glg:gl glv:gv grn:gn guj:gu hat:ht hau:ha heb:he her:hz hin:hi hmo:ho hrv:hr \
hun:hu hye:hy ibo:ig ido:io iii:ii iku:iu ile:ie in:id ina:ia ind:id ipk:ik isl:is ita:it iw:he jav:jv jaw:jw ji:yi \
jpn:ja kal:kl kan:kn kas:ks kat:ka kau:kr kaz:kk khm:km kik:ki kin:rw kir:ky kom:kv kon:kg kor:ko kua:kj kur:ku \
lao:lo lat:la lav:lv lim:li lin:ln lit:lt ltz:lb lub:lu lug:lg mah:mh mal:ml mar:mr mkd:mk mlg:mg mlt:mt mon:mn \
mri:mi msa:ms mya:my nau:na nav:nv nbl:nr nde:nd ndo:ng nep:ne nld:nl nno:nn nob:nb nor:no nya:ny oci:oc oji:oj \
ori:or orm:om oss:os pan:pa pli:pi pol:pl por:pt pus:ps que:qu roh:rm ron:ro run:rn rus:ru sag:sg san:sa sin:si \
slk:sk slv:sl sme:se smo:sm sna:sn snd:sd som:so sot:st spa:es sqi:sq srd:sc srp:sr ssw:ss sun:su swa:sw swe:sv \
tah:ty tam:ta tat:tt tel:te tgk:tg tha:th tir:ti ton:to tsn:tn tso:ts tuk:tk tur:tr twi:tw uig:ug ukr:uk urd:ur \
uzb:uz ven:ve vie:vi vol:vo wln:wa wol:wo xho:xh yid:yi yor:yo zha:za zho:zh zul:zu";

/// Whole tags registered before BCP 47, with their replacement in ICU.
const GRANDFATHERED: &[(&str, &str)] = &[
    ("art-lojban", "jbo"),
    ("cel-gaulish", "xtg"),
    ("en-gb-oed", "en-GB-x-oed"),
    ("i-ami", "ami"),
    ("i-bnn", "bnn"),
    ("i-default", "en-x-i-default"),
    ("i-enochian", "und-x-i-enochian"),
    ("i-hak", "hak"),
    ("i-klingon", "tlh"),
    ("i-lux", "lb"),
    ("i-mingo", "see-x-i-mingo"),
    ("i-navajo", "nv"),
    ("i-pwn", "pwn"),
    ("i-tao", "tao"),
    ("i-tay", "tay"),
    ("i-tsu", "tsu"),
    ("no-bok", "nb"),
    ("no-nyn", "nn"),
    ("sgn-be-fr", "sfb"),
    ("sgn-be-nl", "vgt"),
    ("sgn-ch-de", "sgg"),
    ("zh-guoyu", "cmn"),
    ("zh-hakka", "hak"),
    ("zh-min", "nan-x-zh-min"),
    ("zh-min-nan", "nan"),
    ("zh-xiang", "hsn"),
];

/// Languages known by ICU, which are the only valid ones.
const LANGUAGES: &str = "aa ab ace ach ada ady ae aeb af afh agq ain ak akk akz ale aln alt am an ang anp ar arc arn aro arp arq ars arw \
ary arz as asa ase ast av avk awa ay az ba bal ban bar bas bax bbc bbj be bej bem bew bez bfd bfq bg bgc bgn bho \
bi bik bin bjn bkm bla blo bm bn bo bpy bqi br bra brh brx bs bss bua bug bum byn byv ca cad car cay cch ccp ce \
ceb cgg ch chb chg chk chm chn cho chp chr chy ckb co cop cps cr crh cs csb csw cu cv cy da dak dar dav day de \
del den dgr din dje doi dra dsb dtp dua dum dv dyo dyu dz dzg ebu ee efi egl egy eka el elx en enm eo es esu et \
eu ewo ext fa fan fat ff fi fil fit fiu fj fo fon fr frc frm fro frp frr frs fur fy ga gaa gag gan gay gba gbz \
gd gem gez gil gl glk gmh gn goh gom gon gor got grb grc gsw gu guc gur guz gv gwi ha hai hak haw he hi hif hil \
him hit hmn ho hr hsb hsn ht hu hup hy hz ia iba ibb id ie ig ii ijo ik ilo inc ine inh io ira iro is it iu izh \
ja jam jbo jgo jmc jpr jrb jut jv ka kaa kab kac kaj kam kar kaw kbd kbl kcg kde kea ken kfo kg kgp kha khi kho \
khq khw ki kiu kj kk kkj kl kln km kmb kn ko koi kok kos kpe kr krc kri krj krl kro kru ks ksb ksf ksh ku kum \
kut kv kw kxv ky la lad lag lah lam lb lez lfn lg li lij liv lkt lmo ln lo lol loz lrc lt ltg lu lua lui lun luo \
lus luy lv lzh lzz mad maf mag mai mak man map mas mde mdf mdh mdr men mer mfe mg mga mgh mgo mh mi mic min mis \
mk mkh ml mn mnc mni mno moh mos mr mrj ms mt mua mul mun mus mwl mwr mwv my mye myn myv mzn na nah nai nan nap \
naq nb nd nds ne new ng nia nic niu njo nl nmg nn nnh no nog non nov nqo nr nso nub nus nv nwc ny nym nyn nyo \
nzi oc oj om or os osa ota oto pa paa pag pal pam pap pau pcd pcm pdc pdt peo pfl phi phn pi pl pms pnt pon pra \
prg pro ps pt qu quc qug raj rap rar rgn rif rm rn ro roa rof rom rtm ru rue rug rup rw rwk sa sad sah sai sal \
sam saq sas sat saz sba sbp sc scn sco sd sdc sdh se see seh sei sel sem ses sg sga sgn sgs shi shn shu si sid \
sio sit sk sl sla sli sly sm sma smi smj smn sms sn snk so sog son sq sr srn srr ss ssa ssy st stq su suk sus \
sux sv sw swb syc syr szl ta tai tcy te tem teo ter tet tg th ti tig tiv tk tkl tkr tlh tli tly tmh tn to tog \
tok tpi tr tru trv ts tsd tsi tt ttt tum tup tut tvl tw twq ty tyv tzm udm ug uga uk umb ur uz vai ve vec vep vi \
vls vmf vmw vo vot vro vun wa wae wak wal war was wbp wen wo wuu xal xh xmf xnr xog yao yap yav ybb yi yo ypk \
yrl yue za zap zbl zea zen zgh zh znd zu zun zxx zza";

/// True if the language of the tag exists. What follows the language is not checked.
pub fn is_valid(tag: &str) -> bool {
    let first = |tag: &str| tag.split('-').next().unwrap_or_default().to_ascii_lowercase();
    // deprecated, but known by `normalize`
    if ["in", "iw", "ji", "jw"].contains(&first(tag).as_str()) {
        return false;
    }
    let language = first(&normalize(tag));
    LANGUAGES.split_ascii_whitespace().any(|l| l == language)
}

/// Canonical form of a BCP 47 tag. Anything after the first malformed part is ignored: `und` when nothing is left.
/// Blank tags give an empty string.
pub fn normalize(tag: &str) -> String {
    if tag.trim().is_empty() {
        return String::new();
    }
    let lower = tag.to_ascii_lowercase();
    if let Some((_, replacement)) = GRANDFATHERED.iter().find(|(old, _)| *old == lower) {
        return replacement.to_string();
    }
    let mut parts: Vec<&str> = lower.split('-').collect();
    // extended languages, like `zh-yue`
    let extended = parts[1..]
        .iter()
        .take(3)
        .take_while(|p| p.len() == 3 && p.bytes().all(|b| b.is_ascii_alphabetic()))
        .count();
    if extended > 0 && matches!(parts[0].len(), 2 | 3) {
        parts[0] = parts[1];
        parts.drain(1..=extended);
    }
    match parts[0] {
        "x" => parts.insert(0, "und"),
        "root" => parts[0] = "und",
        _ => {}
    }
    if let Some((_, to)) = REPLACED
        .split_ascii_whitespace()
        .filter_map(|r| r.split_once(':'))
        .find(|(from, _)| *from == parts[0])
    {
        parts[0] = to;
    }
    let language = parts[0].to_string();
    if !(2..=8).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_alphabetic()) {
        return "und".to_string();
    }
    // the parser refuses languages longer than 3 letters, but ICU4J accepts them
    parts[0] = "und";
    loop {
        if let Ok(locale) = Locale::try_from_str(&parts.join("-")) {
            return locale.to_string().replacen("und", &language, 1);
        }
        parts.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Results taken from ICU4J.
    #[test]
    fn same_as_icu4j() {
        for (tag, expected) in [
            ("", ""),
            ("  ", ""),
            ("en", "en"),
            ("EN", "en"),
            ("en-us", "en-US"),
            ("en_US", "und"),
            ("eng", "en"),
            ("eng-US", "en-US"),
            ("fra", "fr"),
            ("ger", "ger"),
            ("iw", "he"),
            ("iw-IL", "he-IL"),
            ("in", "id"),
            ("mo", "mo"),
            ("jp", "jp"),
            ("english", "english"),
            ("zh-hans-cn", "zh-Hans-CN"),
            ("zh-yue-HK", "yue-HK"),
            ("zh-Hant-xx-bad!", "zh-Hant-XX"),
            ("fr-", "fr"),
            ("en--US", "en"),
            ("fr-FR-FR", "fr-FR"),
            ("fr-FR,en", "fr"),
            ("  fr", "und"),
            ("én", "und"),
            ("a", "und"),
            ("abcdefghi", "und"),
            ("root", "und"),
            ("english-us", "english-US"),
            ("es-419", "es-419"),
            ("de-1996-DE", "de-1996"),
            ("en-variant-variant", "en-variant"),
            ("en-US-variant-1996-x-a-b", "en-US-1996-variant-x-a-b"),
            ("en-US-x-y", "en-US-x-y"),
            ("x-foo", "und-x-foo"),
            ("en-x", "en"),
            ("en-a-bb-cc", "en-a-bb-cc"),
            ("en-u-nu-latn-ca-buddhist", "en-u-ca-buddhist-nu-latn"),
            ("art-lojban", "jbo"),
            ("i-klingon", "tlh"),
            ("en-GB-oed", "en-GB-x-oed"),
            ("zh-min-nan", "nan"),
        ] {
            assert_eq!(normalize(tag), expected, "{tag}");
        }
    }

    /// Results taken from ICU4J.
    #[test]
    fn validity() {
        for tag in [
            "en", "EN", "fra", "fra-BE", "en-us", "JA", "ja-JP", "zh-Hans", "zh-yue", "fil", "deu", "mul", "en-",
            "fr-FR,en",
        ] {
            assert!(is_valid(tag), "{tag}");
        }
        for tag in [
            "", "und", "jp", "jp-JP", "english", "x-foo", "en_US", " en", "iw", "in", "mo", "sh", "ger", "cmn", "a",
        ] {
            assert!(!is_valid(tag), "{tag}");
        }
    }
}
