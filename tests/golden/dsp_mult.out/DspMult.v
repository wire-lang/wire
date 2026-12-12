// DspMult::<16>  (src/root.wire)
`timescale 1ns / 1ns
module DspMult (
    input wire clk,
    input wire rst,
    input wire input_a_tvalid,
    input wire signed [15:0] input_a_tdata,
    input wire input_b_tvalid,
    input wire signed [15:0] input_b_tdata,
    input wire output_tready,
    output wire input_a_tready,
    output wire input_b_tready,
    output wire output_tvalid,
    output wire signed [31:0] output_tdata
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
    wire [15:0] input_a_tdata_u = $unsigned(input_a_tdata);
    wire [15:0] input_b_tdata_u = $unsigned(input_b_tdata);
    wire transfer = output_tvalid & output_tready;
    wire [31:0] product_t0 = $signed(a1) * $signed(b1);
    always @(posedge clk) begin
        if (rst) begin
            a0 <= 16'd0;
            a1 <= 16'd0;
            b0 <= 16'd0;
            b1 <= 16'd0;
            product <= 32'd0;
            result <= 32'd0;
        end else begin
            a0 <= transfer ? input_a_tdata_u : a0;
            a1 <= transfer ? a0 : a1;
            b0 <= transfer ? input_b_tdata_u : b0;
            b1 <= transfer ? b0 : b1;
            product <= transfer ? product_t0 : product;
            result <= transfer ? product : result;
        end
    end
    assign input_a_tready = input_b_tvalid & output_tready;
    assign input_b_tready = input_a_tvalid & output_tready;
    assign output_tvalid = input_a_tvalid & input_b_tvalid;
    assign output_tdata = $signed(result);
endmodule
