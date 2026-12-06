`timescale 1ns / 1ns
module uart__DATA_WIDTH_8 (
    input wire clk,
    input wire rst,
    input wire [7:0] s_axis_tdata,
    input wire s_axis_tvalid,
    input wire m_axis_tready,
    input wire rxd,
    input wire [15:0] prescale,
    output wire s_axis_tready,
    output wire [7:0] m_axis_tdata,
    output wire m_axis_tvalid,
    output wire txd,
    output wire tx_busy,
    output wire rx_busy,
    output wire rx_overrun_error,
    output wire rx_frame_error
);
    wire _t30;
    wire _t24;
    wire [7:0] _t17;
    wire _t16;
    wire _t31;
    wire _t32;
    wire _t18;
    wire _t19;
    wire _t20;
    wire _t25;
    wire [7:0] _t26;
    UartRx__W_8 rx (.clk(clk), .rst(rst), .rxd(rxd), .prescale(prescale), .dst_ready(m_axis_tready), .dst_valid(_t16), .dst_data(_t17), .busy(_t18), .overrun_error(_t19), .frame_error(_t20));
    AsStream__T_u8 s_axis (.data(s_axis_tdata), .valid(s_axis_tvalid), .dst_ready(_t30), .ready(_t24), .dst_valid(_t25), .dst_data(_t26));
    UartTx__W_8 tx (.clk(clk), .rst(rst), .src_valid(_t25), .src_data(_t26), .prescale(prescale), .src_ready(_t30), .txd(_t31), .busy(_t32));
    assign s_axis_tready = _t24;
    assign m_axis_tdata = _t17;
    assign m_axis_tvalid = _t16;
    assign txd = _t31;
    assign tx_busy = _t32;
    assign rx_busy = _t18;
    assign rx_overrun_error = _t19;
    assign rx_frame_error = _t20;
endmodule
