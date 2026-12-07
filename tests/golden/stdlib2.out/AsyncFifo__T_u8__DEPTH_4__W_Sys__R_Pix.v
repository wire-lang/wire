`timescale 1ns / 1ns
module AsyncFifo__T_u8__DEPTH_4__W_Sys__R_Pix (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire src_valid,
    input wire [7:0] src_data,
    input wire dst_ready,
    output wire src_ready,
    output wire dst_valid,
    output wire [7:0] dst_data
);
    reg [2:0] written;
    initial written = 3'd0;
    reg [31:0] words;
    reg [2:0] read;
    initial read = 3'd0;
    reg [7:0] head;
    wire [2:0] _t9;
    wire full = written - _t9 == 3'd4;
    wire _t18 = ~full;
    wire [2:0] _t12;
    wire _t35 = read != _t12;
    wire _t20 = src_valid & _t18;
    wire [4:0] _t23 = {written[1:0], 3'd0};
    wire [2:0] next_read = _t35 & dst_ready ? read + 3'd1 : read;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [31:0] _t44 = words >> {next_read[1:0], 3'd0};
    /* verilator lint_on UNUSEDSIGNAL */
    always @(posedge clk) begin
        if (rst) begin
            written <= 3'd0;
        end else begin
            written <= _t20 ? written + 3'd1 : written;
        end
    end
    always @(posedge clk) begin
        words <= _t20 ? (words & ~(32'hff << _t23)) | {24'd0, src_data} << _t23 : words;
    end
    always @(posedge pclk) begin
        if (prst) begin
            read <= 3'd0;
        end else begin
            read <= next_read;
        end
    end
    always @(posedge pclk) begin
        head <= _t44[7:0];
    end
    GrayCount__W_3__S_Pix__D_Sys read_in_w (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .x(read), .y(_t9));
    GrayCount__W_3__S_Sys__D_Pix written_in_r (.clk(clk), .rst(rst), .pclk(pclk), .prst(prst), .x(written), .y(_t12));
    assign src_ready = _t18;
    assign dst_valid = _t35;
    assign dst_data = head;
endmodule
