`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire dst_ready,
    output wire dst_valid,
    output wire [7:0] dst_data,
    output wire taken
);
    wire _t5;
    wire _t7 = _t5;
    wire _t11;
    wire _t13 = _t11;
    wire _t17;
    wire _t1 = _t17;
    wire [7:0] _t6;
    wire [7:0] _t8 = _t6;
    wire [7:0] _t12;
    wire [7:0] _t14 = _t12;
    wire [7:0] _t18;
    wire [7:0] _t2 = _t18;
    wire _t19 = _t1 & dst_ready;
    wire _t3 = _t19;
    wire _t10;
    wire _t4 = _t10;
    wire _t16;
    wire _t9 = _t16;
    wire _t15 = dst_ready;
    Counter _i0 (.clk(clk), .rst(rst), .out_ready(_t4), .out_valid(_t5), .out_data(_t6));
    Skid__T_u8 _i1 (.clk(clk), .rst(rst), .src_valid(_t7), .src_data(_t8), .dst_ready(_t9), .src_ready(_t10), .dst_valid(_t11), .dst_data(_t12));
    Skid__T_u8 _i2 (.clk(clk), .rst(rst), .src_valid(_t13), .src_data(_t14), .dst_ready(_t15), .src_ready(_t16), .dst_valid(_t17), .dst_data(_t18));
    assign dst_valid = _t1;
    assign dst_data = _t2;
    assign taken = _t3;
endmodule
