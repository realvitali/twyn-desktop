// Shared by Foundry and the Commons. All distances are in unit-radius model space.
// The editor has a full-size sRGB framebuffer; Three's world transmission pass is linear.
export const glassVertex = `
uniform float bodyRadius;
varying vec3 localPoint, localEye, localNormal;
varying vec4 screenPoint;
varying float screenScale;
#ifdef WEAVE
  attribute vec3 strandAxis;
  varying vec3 localAxis;
#endif
void main() {
  #ifdef WEAVE
    localAxis = strandAxis;
  #endif
  localPoint = position / bodyRadius;
  localNormal = normal;
  localEye = (inverse(modelViewMatrix)*vec4(0.,0.,0.,1.)).xyz/bodyRadius;
  screenPoint = projectionMatrix*modelViewMatrix*vec4(position,1.);
  screenScale = projectionMatrix[1][1] * length(modelViewMatrix[0].xyz) * bodyRadius /
    max(.01, -modelViewMatrix[3].z);
  gl_Position = screenPoint;
}`;

export const glassFragment = `
varying vec3 localPoint, localEye, localNormal;
varying vec4 screenPoint;
varying float screenScale;
uniform mat3 normalMatrix;
uniform mat4 projectionMatrix;
#ifdef WEAVE
  varying vec3 localAxis;
#endif
uniform float breath, strike, tube, uMaterial;
uniform vec3 tint;
#ifdef PLANES
  uniform vec4 planes[PLANES];
#endif
#ifdef COMMONS
  uniform sampler2D transmissionSamplerMap;
#elif defined(VAULT)
  uniform sampler2D vaultMap;
  uniform vec2 resolution;
#endif

vec3 room(vec2 shift) {
  #ifdef COMMONS
    vec2 uv = .5 + .5 * screenPoint.xy / screenPoint.w;
    // Match the angular size of this avatar, not the entire viewport.
    vec2 off = shift * min(1.,screenScale*3.) * vec2(projectionMatrix[0][0]/projectionMatrix[1][1],1.);
    return vec3(texture2D(transmissionSamplerMap,uv+off*.973).r,
                texture2D(transmissionSamplerMap,uv+off).g,
                texture2D(transmissionSamplerMap,uv+off*1.027).b);
  #elif defined(VAULT)
    vec2 uv=gl_FragCoord.xy/resolution;
    vec2 off=shift*min(resolution.x,resolution.y)/resolution;
    vec2 d=vec2(.003,.002);
    vec3 rgb=vec3(texture2D(vaultMap,uv+off*.973+d).r,texture2D(vaultMap,uv+off).g,texture2D(vaultMap,uv+off*1.027-d).b);
    return pow(rgb,vec3(2.2));
  #else
    return vec3(.032);
  #endif
}

float traceGlass(vec3 p,vec3 dir,out vec3 back) {
  #ifdef PLANES
    float t=5.;back=vec3(0.);
    for(int i=0;i<PLANES;i++){
      vec3 normal=planes[i].xyz;
      float facing=dot(dir,normal);
      if(facing>.0001){
        float hit=(planes[i].w-dot(normal,p))/facing;
        if(hit<t&&hit>.0001){back=normal;t=hit;}
      }
    }
    return t;
  #else
    // Dense geodes use a bounding sphere, avoiding a 1280-plane loop per pixel.
    float b=dot(p,dir);
    float t=max(.001,-b+sqrt(max(0.,b*b+1.-dot(p,p))));
    back=normalize(p+t*dir);return t;
  #endif
}
float coreDistance(vec3 p,vec3 dir,float travel){
  return length(p+dir*clamp(-dot(p,dir),0.,travel));
}
void main(){
  vec3 p=localPoint,ray=normalize(p-localEye);
  vec3 normal=normalize(localNormal);
  float edge=0.;
  #ifdef PLANES
    normal=vec3(0.);float weight=0.;
    for(int i=0;i<PLANES;i++){
      float gap=max(0.,planes[i].w-dot(planes[i].xyz,p));
      float w=exp(-gap*56.);normal+=planes[i].xyz*w;weight+=w;
    }
    normal=normalize(normal);
    edge=clamp(weight-1.,0.,1.);
  #elif !defined(WEAVE)
    normal=normalize(mix(normal,normalize(cross(dFdx(p),dFdy(p))),.42));
  #endif
  float fresnel=pow(1.-clamp(-dot(ray,normal),0.,1.),4.);
  const float ior=1.24;
  vec3 inside=refract(ray,normal,1./ior),rear;
  #ifdef WEAVE
    // Intersect just the strand we're looking at. Treating the whole knot as a
    // convex hull projects the central light onto every crossing.
    vec3 axis=normalize(localAxis);
    vec3 radial=inside-axis*dot(inside,axis);
    float travel=clamp(-2.*tube*dot(normal,radial)/max(.001,dot(radial,radial)),.01,3.*tube);
    rear=normalize(normal*tube+travel*radial);
  #else
    float travel=traceGlass(p,inside,rear);
  #endif
  vec3 exitPoint=p+inside*travel;
  vec3 outgoing=refract(inside,-rear,ior);
  bool trapped=dot(outgoing,outgoing)<.01;
  vec3 bounce=reflect(inside,rear);
  if(trapped)outgoing=bounce;
  vec3 bend=normalize(normalMatrix*outgoing)-normalize(normalMatrix*ray);
  vec2 shift=.24*bend.xy+.12*travel*(normalMatrix*(inside-ray)).xy;
  #ifdef WEAVE
    shift*=tube*1.8;
  #endif
  vec3 transmission=room(shift)*exp(-travel*vec3(1.14,.97,.86));
  vec3 reflected=normalize(normalMatrix*reflect(ray,normal));
  float strip=dot(reflected,normalize(vec3(-.57,.75,.34)));
  float softbox=smoothstep(.64,.99,strip)*.125+.04*pow(abs(reflected.y),12.);
  vec3 surface=room(.39*reflected.xy)*(.28+fresnel)+vec3(softbox+.065*fresnel);
  float r=coreDistance(p,inside,travel);
  float blur=.075+.055*travel+.04*fresnel;
  float center=exp(-r*r/(blur*blur));
  float scatter=exp(-4.2*length(cross(p,ray)));
  #ifdef WEAVE
    float reflectedR=coreDistance(exitPoint,bounce,travel);
    scatter=exp(-3.1*length(p));
    center=0.;
  #else
    vec3 second;
    float reflectedR=coreDistance(exitPoint,bounce,traceGlass(exitPoint,bounce,second));
  #endif
  float caustic=exp(-reflectedR*5.)*(trapped?.67:.18);
  float light=breath+.74*strike;
  float spill=(.24+.3*strike)*sqrt(edge)+.095*fresnel;
  vec3 inner=tint*light*(.54*scatter+.42*exp(-3.6*r)+.83*center+caustic+spill);
  vec3 lit=transmission+surface+inner;
  lit+=vec3(.14*center+.16*edge*edge)*light;
  // Material finishes on the same optics pipeline.
  if(uMaterial > 2.5) {                     // opal
    float film=fresnel*7.0+(p.x+p.y)*2.5;
    vec3 opal=.5+.5*cos(vec3(film, film+2.09, film+4.19));
    lit=opal*(.3+.5*fresnel)+inner*.72;
  } else if(uMaterial > 1.5) {             // gold
    lit=vec3(.4,.23,.05)+vec3(1.,.82,.45)*(softbox*3.+fresnel*.4)+inner*.12;
  } else if(uMaterial > .5) {             // obsidian
    lit=vec3(.005,.005,.007)+vec3(1.,.72,.38)*(softbox*2.2+fresnel*.28)+inner*.16;
  }
  gl_FragColor=vec4(lit,1.);
  #include <colorspace_fragment>
}`;
