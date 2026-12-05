`timescale 1ns / 1ns
module Pop__N_8 (
    input wire [7:0] a,
    output wire [7:0] count
);
    wire [7:0] _t2 = 8'd0;
    wire _t3 = a[0];
    wire [7:0] _t4 = {7'd0, _t3};
    wire [7:0] _t5 = _t2 + _t4;
    wire _t6 = a[1];
    wire [7:0] _t7 = {7'd0, _t6};
    wire [7:0] _t8 = _t5 + _t7;
    wire _t9 = a[2];
    wire [7:0] _t10 = {7'd0, _t9};
    wire [7:0] _t11 = _t8 + _t10;
    wire _t12 = a[3];
    wire [7:0] _t13 = {7'd0, _t12};
    wire [7:0] _t14 = _t11 + _t13;
    wire _t15 = a[4];
    wire [7:0] _t16 = {7'd0, _t15};
    wire [7:0] _t17 = _t14 + _t16;
    wire _t18 = a[5];
    wire [7:0] _t19 = {7'd0, _t18};
    wire [7:0] _t20 = _t17 + _t19;
    wire _t21 = a[6];
    wire [7:0] _t22 = {7'd0, _t21};
    wire [7:0] _t23 = _t20 + _t22;
    wire _t24 = a[7];
    wire [7:0] _t25 = {7'd0, _t24};
    wire [7:0] _t26 = _t23 + _t25;
    wire [7:0] _t1 = _t26;
    assign count = _t1;
endmodule
