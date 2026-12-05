`timescale 1ns / 1ns
module DspMult__WIDTH_16 (
    input wire clk,
    input wire rst,
    input wire signed [15:0] input_a_tdata,
    input wire input_a_tvalid,
    input wire signed [15:0] input_b_tdata,
    input wire input_b_tvalid,
    input wire output_tready,
    output wire input_a_tready,
    output wire input_b_tready,
    output wire signed [31:0] output_tdata,
    output wire output_tvalid
);
    reg [15:0] a0;
    initial a0 = 16'd0;
    reg [15:0] a1;
    initial a1 = 16'd0;
    reg [15:0] b0;
    initial b0 = 16'd0;
    reg [15:0] b1;
    initial b1 = 16'd0;
    reg [31:0] product;
    initial product = 32'd0;
    reg [31:0] result;
    initial result = 32'd0;
    wire [15:0] _t0 = $unsigned(input_a_tdata);
    wire [15:0] _t2 = $unsigned(input_b_tdata);
    wire _t15 = input_b_tvalid & output_tready;
    wire _t5 = _t15;
    wire _t16 = input_a_tvalid & output_tready;
    wire _t6 = _t16;
    wire [31:0] _t7 = result;
    wire _t17 = input_a_tvalid & input_b_tvalid;
    wire _t8 = _t17;
    wire _t18 = input_a_tvalid & input_b_tvalid;
    wire _t19 = _t18 & output_tready;
    wire transfer = _t19;
    wire [31:0] _t21 = {{16{a1[15]}}, a1};
    wire [31:0] _t22 = {{16{b1[15]}}, b1};
    wire [31:0] _t23 = _t21 * _t22;
    wire [15:0] _t24 = transfer ? _t0 : a0;
    wire [15:0] _t25 = transfer ? a0 : a1;
    wire [15:0] _t26 = transfer ? _t2 : b0;
    wire [15:0] _t27 = transfer ? b0 : b1;
    wire [31:0] _t28 = transfer ? _t23 : product;
    wire [31:0] _t29 = transfer ? product : result;
    always @(posedge clk) begin
        if (rst) begin
            a0 <= 16'd0;
            a1 <= 16'd0;
            b0 <= 16'd0;
            b1 <= 16'd0;
            product <= 32'd0;
            result <= 32'd0;
        end else begin
            a0 <= _t24;
            a1 <= _t25;
            b0 <= _t26;
            b1 <= _t27;
            product <= _t28;
            result <= _t29;
        end
    end
    assign input_a_tready = _t5;
    assign input_b_tready = _t6;
    assign output_tdata = $signed(_t7);
    assign output_tvalid = _t8;
endmodule
